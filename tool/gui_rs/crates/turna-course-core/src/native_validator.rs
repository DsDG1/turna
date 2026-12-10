//! Native Rust course validator & linter — zero Python runtime dependency.
//!
//! Faithfully mirrors ALL `tool/course_cli.py` `_validate_course` & `cmd_lint` rules
//! (including guide pages, dialogue scenes, reviewPolicy, readingPassage, multiSelect,
//! all 42 optional interaction field types, pedagogy evaluation, and audio asset lint).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use serde_json::{json, Value};

use crate::io::load_course;
use crate::media_service::{is_internal_media_uri, resolve_course_asset_path};
use crate::model::{CourseBundle, Lesson};
use crate::pedagogy::{evaluate_lesson_pedagogy, is_valid_cefr_level};
use crate::schema::{ALLOWED_TAGS, POS_TAGS};
use crate::validator::{CourseValidator, Problem, ProblemLevel, ValidationResult};

pub const MAX_UNITS_PER_SECTION: usize = 60;
pub const MAX_LESSONS_PER_UNIT: usize = 40;

const REVIEW_POOL_TYPES: &[&str] = &[
    "multipleChoice",
    "multiSelect",
    "fillBlank",
    "translateSentence",
    "listenAndPick",
    "typeTheWord",
    "reorderSentence",
    "readingMcq",
    "readingTrueFalse",
    "readingShortAnswer",
    "readAloud",
];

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
        self.lint_bundle_with_dir(bundle, None)
    }

    pub fn lint_bundle_with_dir(
        &self,
        bundle: &CourseBundle,
        course_dir: Option<&Path>,
    ) -> Vec<Problem> {
        let mut problems = Vec::new();
        lint_bundle_impl(bundle, course_dir, &mut problems);
        problems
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
            Ok(bundle) => self.lint_bundle_with_dir(&bundle, Some(course_dir)),
            Err(_) => Vec::new(),
        }
    }

    fn validate_bundle_in_memory(&self, bundle: &CourseBundle) -> Option<ValidationResult> {
        Some(self.validate_bundle(bundle))
    }

    fn lint_bundle_in_memory(
        &self,
        bundle: &CourseBundle,
        course_dir: Option<&Path>,
    ) -> Option<Vec<Problem>> {
        Some(self.lint_bundle_with_dir(bundle, course_dir))
    }
}

fn err(problems: &mut Vec<Problem>, msg: impl Into<String>, path: impl Into<String>) {
    problems.push(Problem {
        level: ProblemLevel::Error,
        message: msg.into(),
        path: path.into(),
    });
}

fn warn(problems: &mut Vec<Problem>, msg: impl Into<String>, path: impl Into<String>) {
    problems.push(Problem {
        level: ProblemLevel::Warning,
        message: msg.into(),
        path: path.into(),
    });
}

fn is_json_strict_int(v: &Value) -> bool {
    (v.is_i64() || v.is_u64()) && !v.is_boolean()
}

fn collect_word_ids_in_value(val: &Value, out: &mut BTreeSet<String>) {
    match val {
        Value::Object(map) => {
            let is_anki_html =
                map.get("runtimeType").and_then(Value::as_str) == Some("ankiHtmlCard");
            if !is_anki_html {
                if let Some(id) = map.get("wordId").and_then(Value::as_str) {
                    if !id.is_empty() {
                        out.insert(id.to_string());
                    }
                }
            }
            if let Some(wfm) = map.get("wordFormMap").and_then(Value::as_object) {
                for target in wfm.values() {
                    if let Some(id) = target.as_str() {
                        if !id.is_empty() {
                            out.insert(id.to_string());
                        }
                    }
                }
            }
            for key in ["linkedWordIds", "targetWordIds"] {
                if let Some(arr) = map.get(key).and_then(Value::as_array) {
                    for v in arr.iter().filter_map(Value::as_str) {
                        if !v.is_empty() {
                            out.insert(v.to_string());
                        }
                    }
                }
            }
            for child in map.values() {
                collect_word_ids_in_value(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_word_ids_in_value(child, out);
            }
        }
        _ => {}
    }
}

fn collect_audio_assets_in_value(val: &Value, out: &mut BTreeSet<String>) {
    match val {
        Value::Object(map) => {
            if let Some(s) = map.get("audioAsset").and_then(Value::as_str) {
                let t = s.trim();
                if !t.is_empty() {
                    out.insert(t.to_string());
                }
            }
            for key in ["audioAssets", "frontAudioAssets", "backAudioAssets"] {
                if let Some(arr) = map.get(key).and_then(Value::as_array) {
                    for v in arr.iter().filter_map(Value::as_str) {
                        let t = v.trim();
                        if !t.is_empty() {
                            out.insert(t.to_string());
                        }
                    }
                }
            }
            for child in map.values() {
                collect_audio_assets_in_value(child, out);
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_audio_assets_in_value(child, out);
            }
        }
        _ => {}
    }
}

fn is_listening_lesson(lesson: &Lesson) -> bool {
    lesson.template.as_deref() == Some("listening")
        || lesson.lesson_type.as_deref() == Some("listening")
        || lesson
            .content
            .get("listeningPhases")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
}

// =========================================================================
// VALIDATE (100% parity with tool/course_cli.py:_validate_course)
// =========================================================================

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
        for eid in &g.example_expression_ids {
            if !eid.is_empty() && !expr_ids.contains(eid.as_str()) {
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

    // 2. Sections, Units, Lessons structure & ID uniqueness
    if bundle.index.sections.len() != bundle.sections.len() {
        err(
            problems,
            format!(
                "Index sections count ({}) does not match sections count ({})",
                bundle.index.sections.len(),
                bundle.sections.len()
            ),
            "index.json",
        );
    }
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
            if shell.id != sid {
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

    // 3. Vocab & expression metadata checks (strict type check on level, learningGoal, introducedInLessonId)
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
        let file = if kind == "word" {
            "vocab.json"
        } else {
            "expressions.json"
        };
        if let Some(lv) = level {
            if lv.trim() != lv || !is_valid_cefr_level(lv) {
                err(
                    problems,
                    format!("{kind} {id} has unknown level {lv:?}"),
                    file,
                );
            }
        }
        if let Some(goal_val) = extra.get("learningGoal") {
            match goal_val.as_str() {
                Some("recognition") | Some("production") => {}
                _ => err(
                    problems,
                    format!("{kind} {id} learningGoal must be recognition or production"),
                    file,
                ),
            }
        }
        if let Some(intro_val) = extra.get("introducedInLessonId") {
            if !intro_val.is_null() {
                match intro_val.as_str() {
                    Some(intro_lid) if !intro_lid.is_empty() && lesson_ids.contains(intro_lid) => {}
                    Some(intro_lid) => err(
                        problems,
                        format!("{kind} {id} has unknown introducedInLessonId {intro_lid}"),
                        file,
                    ),
                    None => err(
                        problems,
                        format!("{kind} {id} introducedInLessonId must be a string"),
                        file,
                    ),
                }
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

    // normalize_flat_lesson parity (`course_cli.py:184-213`):
    // reject declaring both `stages` and `questions`; normalize flat `questions` into a stage.
    let has_raw_stages = lesson.content.contains_key("stages");
    let has_raw_questions = lesson.content.contains_key("questions");
    if has_raw_stages && has_raw_questions {
        err(
            problems,
            format!("Lesson {lid} must not declare both stages and questions"),
            sec_path,
        );
        return;
    }
    let normalized_stages_owned: Option<Vec<Value>> = if !has_raw_stages && has_raw_questions {
        match lesson.content.get("questions") {
            Some(Value::Array(items)) => Some(vec![json!({
                "id": format!("{lid}-stage"),
                "name": lesson.name,
                "items": items
            })]),
            _ => {
                err(
                    problems,
                    format!("Lesson {lid} questions must be a list"),
                    sec_path,
                );
                return;
            }
        }
    } else {
        None
    };

    let content = &lesson.content;
    let stages_slice: Option<&[Value]> = normalized_stages_owned
        .as_deref()
        .or_else(|| content.get("stages").and_then(Value::as_array).map(Vec::as_slice));
    let sub_lessons = content.get("subLessons").and_then(Value::as_array);
    let listening_phases = content.get("listeningPhases").and_then(Value::as_array);
    let pages = content.get("pages").and_then(Value::as_array);
    let reading_passage = content
        .get("readingPassage")
        .or_else(|| content.get("passage"));

    let has_stages = stages_slice.is_some_and(|a| !a.is_empty());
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
            if stages_slice.is_some_and(|s| s.len() > 1) {
                err(
                    problems,
                    format!(
                        "Lesson {lid} uses template mastery and should have a single stage, but has {}",
                        stages_slice.unwrap().len()
                    ),
                    sec_path,
                );
            }
        }
        "legacy" | "review" if !has_stages && !has_sub_lessons && !has_listening => {
            err(
                problems,
                format!("Lesson {lid} has no stages, subLessons, or listeningPhases"),
                sec_path,
            );
            return;
        }
        _ => {}
    }

    // readingPassage validation (`course_cli.py:633-655`)
    if let Some(rp) = reading_passage.and_then(Value::as_object) {
        let mut rp_words = BTreeSet::new();
        collect_word_ids_in_value(&Value::Object(rp.clone()), &mut rp_words);
        for wid in rp_words {
            if !vocab_ids.contains(wid.as_str()) {
                err(
                    problems,
                    format!("Lesson {lid} readingPassage references missing wordId {wid}"),
                    sec_path,
                );
            }
        }
        if let Some(wfm_val) = rp.get("wordFormMap") {
            let valid = wfm_val.as_object().is_some_and(|map| {
                map.iter().all(|(k, v)| {
                    !k.trim().is_empty() && v.as_str().is_some_and(|s| !s.trim().is_empty())
                })
            });
            if !valid {
                err(
                    problems,
                    format!(
                        "Lesson {lid} readingPassage wordFormMap must map non-empty surface forms to word ids"
                    ),
                    sec_path,
                );
            }
        }
    }

    if let Some(st) = stages_slice.filter(|a| !a.is_empty()) {
        validate_stages(lid, sec_path, st, vocab_ids, expr_ids, problems, "");
    }
    if let Some(raw_pages) = content.get("pages") {
        if has_pages || template == "guide" {
            validate_guide_pages(lid, sec_path, raw_pages, vocab_ids, problems);
        }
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

    if template == "dialogue" {
        validate_dialogue_scene(lesson, stages_slice.unwrap_or(&[]), sec_path, problems);
    }
    if let Some(policy) = content.get("reviewPolicy") {
        if !policy.is_null() {
            validate_review_policy(lesson, stages_slice.unwrap_or(&[]), policy, sec_path, problems);
        }
    }
}

fn validate_guide_pages(
    lesson_id: &str,
    sec_path: &str,
    pages_val: &Value,
    vocab_ids: &HashSet<&str>,
    problems: &mut Vec<Problem>,
) {
    let Some(pages) = pages_val.as_array() else {
        err(
            problems,
            format!("Guide lesson {lesson_id} pages must be a list"),
            sec_path,
        );
        return;
    };
    let mut page_ids = HashSet::new();
    let mut block_ids = HashSet::new();

    for page in pages {
        let Some(p_obj) = page.as_object() else {
            err(
                problems,
                format!("Guide lesson {lesson_id} has an invalid page"),
                sec_path,
            );
            continue;
        };
        let page_id = p_obj.get("id").and_then(Value::as_str).unwrap_or("");
        if page_id.is_empty() {
            err(
                problems,
                format!("Guide lesson {lesson_id} has a page with an empty id"),
                sec_path,
            );
        } else if !page_ids.insert(page_id) {
            err(
                problems,
                format!("Duplicate guide page id {page_id} in {lesson_id}"),
                sec_path,
            );
        }
        if p_obj
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .is_empty()
        {
            err(
                problems,
                format!("Guide page {page_id} has an empty title"),
                sec_path,
            );
        }
        let Some(blocks) = p_obj
            .get("blocks")
            .and_then(Value::as_array)
            .filter(|a| !a.is_empty())
        else {
            err(
                problems,
                format!("Guide page {page_id} has no blocks"),
                sec_path,
            );
            continue;
        };
        if p_obj.get("nextSubLessonId").is_some_and(|v| !v.is_null())
            && p_obj.get("nextLessonId").is_none_or(Value::is_null)
        {
            err(
                problems,
                format!("Guide page {page_id} has nextSubLessonId without nextLessonId"),
                sec_path,
            );
        }

        for block in blocks {
            let Some(b_obj) = block.as_object() else {
                err(
                    problems,
                    format!("Guide page {page_id} has an invalid block"),
                    sec_path,
                );
                continue;
            };
            let block_id = b_obj.get("id").and_then(Value::as_str).unwrap_or("");
            if block_id.is_empty() {
                err(
                    problems,
                    format!("Guide page {page_id} has a block with an empty id"),
                    sec_path,
                );
            } else if !block_ids.insert(block_id) {
                err(
                    problems,
                    format!("Duplicate guide block id {block_id} in {lesson_id}"),
                    sec_path,
                );
            }
            let rt = b_obj.get("runtimeType").and_then(Value::as_str);
            match rt {
                Some("text") => {
                    if b_obj
                        .get("body")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .is_empty()
                    {
                        err(
                            problems,
                            format!("Guide text block {block_id} has an empty body"),
                            sec_path,
                        );
                    }
                }
                Some("terms") => {
                    let Some(items) = b_obj
                        .get("items")
                        .and_then(Value::as_array)
                        .filter(|a| !a.is_empty())
                    else {
                        err(
                            problems,
                            format!("Guide terms block {block_id} has no items"),
                            sec_path,
                        );
                        continue;
                    };
                    for term in items {
                        let Some(t_obj) = term.as_object() else {
                            err(
                                problems,
                                format!("Guide terms block {block_id} has an empty term"),
                                sec_path,
                            );
                            continue;
                        };
                        let text = t_obj.get("text").and_then(Value::as_str).unwrap_or("").trim();
                        if text.is_empty() {
                            err(
                                problems,
                                format!("Guide terms block {block_id} has an empty term"),
                                sec_path,
                            );
                            continue;
                        }
                        if let Some(wid_val) = t_obj.get("wordId") {
                            if !wid_val.is_null() {
                                let wid = wid_val.as_str().unwrap_or("");
                                if !vocab_ids.contains(wid) {
                                    err(
                                        problems,
                                        format!("Guide term {text} references missing wordId {wid}"),
                                        sec_path,
                                    );
                                }
                            }
                        }
                    }
                }
                Some("classification") => {
                    let categories = b_obj.get("categories").and_then(Value::as_array);
                    let cards = b_obj.get("cards").and_then(Value::as_array);
                    let cats: &[Value] = match categories {
                        Some(c) if c.len() >= 2 => c,
                        _ => {
                            err(
                                problems,
                                format!(
                                    "Guide classification {block_id} needs at least two categories"
                                ),
                                sec_path,
                            );
                            &[]
                        }
                    };
                    let card_list: &[Value] = match cards {
                        Some(c) if !c.is_empty() => c,
                        _ => {
                            err(
                                problems,
                                format!("Guide classification {block_id} has no cards"),
                                sec_path,
                            );
                            &[]
                        }
                    };
                    let mut cat_ids = HashSet::new();
                    for cat in cats {
                        let Some(c_obj) = cat.as_object() else {
                            continue;
                        };
                        let cid = c_obj.get("id").and_then(Value::as_str).unwrap_or("");
                        let label = c_obj.get("label").and_then(Value::as_str).unwrap_or("").trim();
                        if cid.is_empty() {
                            err(
                                problems,
                                format!("Guide classification {block_id} has an invalid category"),
                                sec_path,
                            );
                        } else {
                            if label.is_empty() {
                                err(
                                    problems,
                                    format!("Guide classification {block_id} has an invalid category"),
                                    sec_path,
                                );
                            }
                            if !cat_ids.insert(cid) {
                                err(
                                    problems,
                                    format!("Duplicate category id {cid} in {block_id}"),
                                    sec_path,
                                );
                            }
                        }
                    }
                    let mut card_ids = HashSet::new();
                    for card in card_list {
                        let Some(c_obj) = card.as_object() else {
                            continue;
                        };
                        let cid = c_obj.get("id").and_then(Value::as_str).unwrap_or("");
                        let text = c_obj.get("text").and_then(Value::as_str).unwrap_or("").trim();
                        if cid.is_empty() || text.is_empty() {
                            err(
                                problems,
                                format!("Guide classification {block_id} has an invalid card"),
                                sec_path,
                            );
                        } else if !card_ids.insert(cid) {
                            err(
                                problems,
                                format!("Duplicate classification card id {cid} in {block_id}"),
                                sec_path,
                            );
                        }
                        let cat_ref = c_obj
                            .get("categoryId")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if !cat_ids.contains(cat_ref) {
                            err(
                                problems,
                                format!(
                                    "Guide classification card {cid} references missing category {cat_ref}"
                                ),
                                sec_path,
                            );
                        }
                    }
                }
                Some("suffixBuilder") => {
                    let Some(examples) = b_obj
                        .get("examples")
                        .and_then(Value::as_array)
                        .filter(|a| !a.is_empty())
                    else {
                        err(
                            problems,
                            format!("Guide suffix builder {block_id} has no examples"),
                            sec_path,
                        );
                        continue;
                    };
                    let mut ex_ids = HashSet::new();
                    for ex in examples {
                        let Some(e_obj) = ex.as_object() else {
                            continue;
                        };
                        let eid = e_obj.get("id").and_then(Value::as_str).unwrap_or("");
                        let root = e_obj.get("root").and_then(Value::as_str).unwrap_or("").trim();
                        let root_m = e_obj
                            .get("rootMeaning")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        if eid.is_empty() || root.is_empty() || root_m.is_empty() {
                            err(
                                problems,
                                format!("Guide suffix builder {block_id} has an invalid example"),
                                sec_path,
                            );
                        } else if !ex_ids.insert(eid) {
                            err(
                                problems,
                                format!("Duplicate suffix example id {eid} in {block_id}"),
                                sec_path,
                            );
                        }
                        let Some(steps) = e_obj
                            .get("steps")
                            .and_then(Value::as_array)
                            .filter(|a| !a.is_empty())
                        else {
                            err(
                                problems,
                                format!("Guide suffix example {eid} has no steps"),
                                sec_path,
                            );
                            continue;
                        };
                        for step in steps {
                            let ok = step.as_object().is_some_and(|so| {
                                ["suffix", "result", "meaning"].iter().all(|k| {
                                    so.get(*k)
                                        .and_then(Value::as_str)
                                        .is_some_and(|s| !s.trim().is_empty())
                                })
                            });
                            if !ok {
                                err(
                                    problems,
                                    format!("Guide suffix example {eid} has an incomplete step"),
                                    sec_path,
                                );
                            }
                        }
                    }
                }
                Some("wordOrder") => {
                    let Some(tokens) = b_obj
                        .get("tokens")
                        .and_then(Value::as_array)
                        .filter(|a| !a.is_empty())
                    else {
                        err(
                            problems,
                            format!("Guide word order block {block_id} has no tokens"),
                            sec_path,
                        );
                        continue;
                    };
                    let mut tok_ids = HashSet::new();
                    let mut has_optional = false;
                    for tok in tokens {
                        let Some(t_obj) = tok.as_object() else {
                            continue;
                        };
                        let tid = t_obj.get("id").and_then(Value::as_str).unwrap_or("");
                        let fields_ok = ["text", "role", "meaning"].iter().all(|k| {
                            t_obj
                                .get(*k)
                                .and_then(Value::as_str)
                                .is_some_and(|s| !s.trim().is_empty())
                        });
                        if tid.is_empty() || !fields_ok {
                            err(
                                problems,
                                format!("Guide word order block {block_id} has an invalid token"),
                                sec_path,
                            );
                        } else if !tok_ids.insert(tid) {
                            err(
                                problems,
                                format!("Duplicate sentence token id {tid} in {block_id}"),
                                sec_path,
                            );
                        }
                        if t_obj.get("optional").and_then(Value::as_bool) == Some(true) {
                            has_optional = true;
                        }
                    }
                    if has_optional
                        && b_obj
                            .get("optionalToggleLabel")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .is_empty()
                    {
                        err(
                            problems,
                            format!(
                                "Guide word order block {block_id} has optional tokens but no optionalToggleLabel"
                            ),
                            sec_path,
                        );
                    }
                }
                other => {
                    err(
                        problems,
                        format!("Guide block {block_id} has unknown runtimeType {other:?}"),
                        sec_path,
                    );
                }
            }
        }
    }
}

fn validate_dialogue_scene(
    lesson: &Lesson,
    stages: &[Value],
    sec_path: &str,
    problems: &mut Vec<Problem>,
) {
    let lid = if lesson.id.is_empty() {
        "<unknown>"
    } else {
        lesson.id.as_str()
    };
    let Some(scene) = lesson.content.get("dialogueScene").and_then(Value::as_object) else {
        return;
    };
    let scene_id = scene.get("id").and_then(Value::as_str).unwrap_or("");
    if scene_id.trim().is_empty() {
        err(
            problems,
            format!("Dialogue lesson {lid} has empty scene id"),
            sec_path,
        );
    }

    let mut characters = HashSet::new();
    if let Some(chars) = scene.get("characters").and_then(Value::as_array) {
        for ch in chars {
            let cid = ch.get("id").and_then(Value::as_str).unwrap_or("");
            let cname = ch.get("name").and_then(Value::as_str).unwrap_or("");
            if cid.trim().is_empty() || cname.trim().is_empty() {
                err(
                    problems,
                    format!("Dialogue scene {scene_id} has character with empty id or name"),
                    sec_path,
                );
            } else if !characters.insert(cid) {
                err(
                    problems,
                    format!("Duplicate dialogue character id: {cid}"),
                    sec_path,
                );
            }
        }
    }

    let turns = scene
        .get("turns")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    if turns.is_empty() {
        err(
            problems,
            format!("Dialogue scene {scene_id} has no turns"),
            sec_path,
        );
    }

    let mut interactions: Vec<&Value> = Vec::new();
    for st in stages {
        if let Some(arr) = st.get("items").and_then(Value::as_array) {
            interactions.extend(arr.iter());
        }
    }
    let mut interaction_by_id: HashMap<&str, &Value> = HashMap::new();
    for item in &interactions {
        let iid = item.get("id").and_then(Value::as_str).unwrap_or("");
        if iid.is_empty() {
            continue;
        }
        if interaction_by_id.insert(iid, *item).is_some() {
            err(
                problems,
                format!("Dialogue interaction id {iid} is not unique"),
                sec_path,
            );
        }
    }

    let mut turn_ids = HashSet::new();
    let mut referenced_ids: Vec<&str> = Vec::new();
    let mut learner_turns = 0usize;

    for turn in turns {
        let tid = turn.get("id").and_then(Value::as_str).unwrap_or("");
        let speaker_id = turn.get("speakerId").and_then(Value::as_str).unwrap_or("");
        if tid.trim().is_empty() {
            err(
                problems,
                format!("Dialogue scene {scene_id} has turn with empty id"),
                sec_path,
            );
        } else if !turn_ids.insert(tid) {
            err(
                problems,
                format!("Duplicate dialogue turn id: {tid}"),
                sec_path,
            );
        }
        if !characters.contains(speaker_id) {
            err(
                problems,
                format!("Dialogue turn {tid} references missing speakerId {speaker_id}"),
                sec_path,
            );
        }

        let text_val = turn.get("text").filter(|v| !v.is_null());
        let inter_val = turn.get("interactionId").filter(|v| !v.is_null());
        let has_text = text_val.is_some();
        let has_inter = inter_val.is_some();
        if has_text == has_inter {
            err(
                problems,
                format!("Dialogue turn {tid} must declare exactly one of text or interactionId"),
                sec_path,
            );
            continue;
        }
        if let Some(tv) = text_val {
            if tv.as_str().unwrap_or("").trim().is_empty() {
                err(
                    problems,
                    format!("Dialogue turn {tid} has empty text"),
                    sec_path,
                );
            }
            continue;
        }

        learner_turns += 1;
        let iid = inter_val.and_then(Value::as_str).unwrap_or("");
        if referenced_ids.contains(&iid) {
            err(
                problems,
                format!("Dialogue interaction {iid} is referenced by multiple turns"),
                sec_path,
            );
        }
        referenced_ids.push(iid);
        match interaction_by_id.get(iid) {
            None => err(
                problems,
                format!("Dialogue turn {tid} references missing interactionId {iid}"),
                sec_path,
            ),
            Some(item) => {
                let rt = item.get("runtimeType").and_then(Value::as_str).unwrap_or("");
                if !REVIEW_POOL_TYPES.contains(&rt) {
                    err(
                        problems,
                        format!("Dialogue turn {tid} references non-response interaction {iid}"),
                        sec_path,
                    );
                }
            }
        }
    }

    if learner_turns == 0 {
        err(
            problems,
            format!("Dialogue scene {scene_id} has no learner response turns"),
            sec_path,
        );
    }
    for item in &interactions {
        let iid = item.get("id").and_then(Value::as_str).unwrap_or("");
        if !iid.is_empty() && !referenced_ids.contains(&iid) {
            err(
                problems,
                format!("Dialogue interaction {iid} is not referenced by a turn"),
                sec_path,
            );
        }
    }
    let authored_ids: Vec<&str> = interactions
        .iter()
        .map(|i| i.get("id").and_then(Value::as_str).unwrap_or(""))
        .collect();
    if referenced_ids.len() == authored_ids.len() && referenced_ids != authored_ids {
        err(
            problems,
            format!("Dialogue learner turns must follow stage item order in {lid}"),
            sec_path,
        );
    }
}

fn validate_review_policy(
    lesson: &Lesson,
    stages: &[Value],
    policy_val: &Value,
    sec_path: &str,
    problems: &mut Vec<Problem>,
) {
    let lid = if lesson.id.is_empty() {
        "<unknown>"
    } else {
        lesson.id.as_str()
    };
    let Some(policy) = policy_val.as_object() else {
        err(
            problems,
            format!("Review lesson {lid} has invalid reviewPolicy"),
            sec_path,
        );
        return;
    };
    if lesson.template.as_deref().unwrap_or("legacy") != "review" {
        err(
            problems,
            format!("Lesson {lid} has reviewPolicy but is not review"),
            sec_path,
        );
    }
    if lesson
        .content
        .get("subLessons")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty())
        || lesson
            .content
            .get("listeningPhases")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
    {
        err(
            problems,
            format!("Review lesson {lid} reviewPolicy requires flat stages"),
            sec_path,
        );
    }

    let pool: Vec<&Value> = stages
        .iter()
        .filter_map(|st| st.get("items").and_then(Value::as_array))
        .flatten()
        .collect();

    let min_items = policy
        .get("minItems")
        .filter(|v| is_json_strict_int(v))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let max_items = policy
        .get("maxItems")
        .filter(|v| is_json_strict_int(v))
        .and_then(Value::as_i64)
        .unwrap_or(-1);

    if min_items < 1 || max_items < min_items {
        err(
            problems,
            format!("Review lesson {lid} must use 1 <= minItems <= maxItems"),
            sec_path,
        );
    }
    if max_items > pool.len() as i64 {
        err(
            problems,
            format!(
                "Review lesson {lid} maxItems {max_items} exceeds pool size {}",
                pool.len()
            ),
            sec_path,
        );
    }
    for item in &pool {
        let rt = item.get("runtimeType").and_then(Value::as_str).unwrap_or("");
        if !REVIEW_POOL_TYPES.contains(&rt) {
            let iid = item.get("id").and_then(Value::as_str).unwrap_or("");
            err(
                problems,
                format!(
                    "Review lesson {lid} pool contains non-gradable or imported item {iid}"
                ),
                sec_path,
            );
        }
    }

    if let Some(weights_val) = policy.get("typeWeights") {
        let Some(weights) = weights_val.as_object() else {
            err(
                problems,
                format!("Review lesson {lid} has invalid typeWeights"),
                sec_path,
            );
            return;
        };
        for (rt, w_val) in weights {
            if !REVIEW_POOL_TYPES.contains(&rt.as_str()) {
                err(
                    problems,
                    format!("Review lesson {lid} has unsupported typeWeight {rt}"),
                    sec_path,
                );
            }
            let valid_w = !w_val.is_boolean()
                && w_val
                    .as_f64()
                    .is_some_and(|w| w.is_finite() && w > 0.0);
            if !valid_w {
                err(
                    problems,
                    format!(
                        "Review lesson {lid} typeWeight {rt} must be finite and greater than zero"
                    ),
                    sec_path,
                );
            }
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
        let ptype = phase
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("dialogue");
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
                format!(
                    "{prefix}Item #{i} in stage {container_id} (lesson {lesson_id}) has empty id"
                ),
                sec_path,
            );
        } else if !item_ids.insert(item_id) {
            err(
                problems,
                format!(
                    "{prefix}Duplicate item id {item_id} in stage {container_id} (lesson {lesson_id})"
                ),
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
        ValKind::Int => is_json_strict_int(v),
        ValKind::Bool => v.is_boolean(),
        ValKind::StrList => v.as_array().is_some_and(|a| a.iter().all(Value::is_string)),
        ValKind::IntList => v
            .as_array()
            .is_some_and(|a| a.iter().all(is_json_strict_int)),
    }
}

fn known_optional_field_kind(name: &str) -> Option<ValKind> {
    use ValKind::*;
    match name {
        "id" | "wordId" | "context" | "grammarPointId" | "expressionId" | "term"
        | "translation" | "pronunciation" | "audioAsset" | "imageAsset" | "example"
        | "prompt" | "sentence" | "hint" | "source" | "expected" | "transcript"
        | "statement" | "expectedAnswer" | "front" | "back" | "frontHtml" | "backHtml"
        | "css" | "mediaBasePath" | "sourceNoteId" | "sourceCardId" | "answerText"
        | "targetText" => Some(Str),
        "correctIndex" | "minSelections" | "maxSelections" => Some(Int),
        "allowJs" => Some(Bool),
        "options" | "choices" | "audioAssets" | "imageAssets" | "frontAudioAssets"
        | "frontImageAssets" | "backAudioAssets" | "backImageAssets" | "acceptedAnswers"
        | "hints" | "scrambled" | "correct" => Some(StrList),
        "correctIndices" => Some(IntList),
        _ => None,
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

    let req_names: HashSet<&str> = reqs.iter().map(|(n, _, _)| *n).collect();
    for &(field, kind, non_empty) in reqs {
        match obj.get(field) {
            None => err(
                problems,
                format!("{loc} is missing required field {field}"),
                sec_path,
            ),
            Some(v) => {
                if !value_matches(v, kind) {
                    err(
                        problems,
                        format!("{loc} field {field} has wrong type"),
                        sec_path,
                    );
                } else if non_empty {
                    let empty = match v {
                        Value::String(s) => s.trim().is_empty(),
                        Value::Array(a) => a.is_empty(),
                        _ => false,
                    };
                    if empty {
                        err(
                            problems,
                            format!("{loc} field {field} must not be empty"),
                            sec_path,
                        );
                    }
                }
            }
        }
    }

    // Optional field type checks (`course_cli.py:1188-1193`)
    for (name, val) in obj {
        if name == "runtimeType" || req_names.contains(name.as_str()) {
            continue;
        }
        if let Some(kind) = known_optional_field_kind(name) {
            if !value_matches(val, kind) {
                err(
                    problems,
                    format!("{loc} field {name} has wrong type"),
                    sec_path,
                );
            }
        }
    }

    // Reject unsupported legacy `"correctAnswer"` on choice types (`course_cli.py:1195-1198`)
    if obj.contains_key("correctAnswer") && req_names.contains("correctIndex") {
        err(
            problems,
            format!("{loc} uses unsupported correctAnswer; use correctIndex"),
            sec_path,
        );
    }

    if matches!(rt, "multipleChoice" | "listenAndPick" | "readingMcq") {
        if let Some(opts) = obj.get("options").and_then(Value::as_array) {
            if opts.iter().all(Value::is_string) {
                let strs: Vec<&str> = opts.iter().filter_map(Value::as_str).collect();
                if strs.len() < 2 {
                    err(
                        problems,
                        format!("{loc} needs at least two options"),
                        sec_path,
                    );
                }
                let uniq: HashSet<String> = strs
                    .iter()
                    .map(|s| crate::grading::fold_turkish(s.trim()))
                    .collect();
                if uniq.len() != strs.len() {
                    err(problems, format!("{loc} has duplicate options"), sec_path);
                }
                if let Some(ci) = obj
                    .get("correctIndex")
                    .filter(|v| is_json_strict_int(v))
                    .and_then(Value::as_i64)
                {
                    if ci < 0 || (ci as usize) >= strs.len() {
                        err(
                            problems,
                            format!("{loc} correctIndex is out of range"),
                            sec_path,
                        );
                    }
                }
            }
        }
    }

    // multiSelect semantics (`course_cli.py:1211-1234`)
    if rt == "multiSelect" {
        if let Some(opts) = obj.get("options").and_then(Value::as_array) {
            if opts.iter().all(Value::is_string) {
                let strs: Vec<&str> = opts.iter().filter_map(Value::as_str).collect();
                if strs.len() < 2 {
                    err(
                        problems,
                        format!("{loc} needs at least two options"),
                        sec_path,
                    );
                }
                let uniq: HashSet<String> = strs
                    .iter()
                    .map(|s| crate::grading::fold_turkish(s.trim()))
                    .collect();
                if uniq.len() != strs.len() {
                    err(problems, format!("{loc} has duplicate options"), sec_path);
                }
                if let Some(indices_arr) = obj.get("correctIndices").and_then(Value::as_array) {
                    if indices_arr.iter().all(is_json_strict_int) {
                        let indices: Vec<i64> =
                            indices_arr.iter().filter_map(Value::as_i64).collect();
                        let uniq_idx: HashSet<i64> = indices.iter().copied().collect();
                        if uniq_idx.len() != indices.len() {
                            err(
                                problems,
                                format!("{loc} correctIndices must be unique"),
                                sec_path,
                            );
                        }
                        if indices.iter().any(|&i| i < 0 || (i as usize) >= strs.len()) {
                            err(
                                problems,
                                format!("{loc} correctIndices are out of range"),
                                sec_path,
                            );
                        }
                        let minimum = obj
                            .get("minSelections")
                            .filter(|v| is_json_strict_int(v))
                            .and_then(Value::as_i64)
                            .unwrap_or(1);
                        let maximum = obj
                            .get("maxSelections")
                            .filter(|v| is_json_strict_int(v))
                            .and_then(Value::as_i64);
                        if minimum < 1 {
                            err(
                                problems,
                                format!("{loc} minSelections must be at least 1"),
                                sec_path,
                            );
                        }
                        if let Some(max_v) = maximum {
                            if minimum > max_v {
                                err(
                                    problems,
                                    format!("{loc} minSelections exceeds maxSelections"),
                                    sec_path,
                                );
                            }
                            if (indices.len() as i64) > max_v {
                                err(
                                    problems,
                                    format!("{loc} has more correct answers than maxSelections"),
                                    sec_path,
                                );
                            }
                        }
                        if (indices.len() as i64) < minimum {
                            err(
                                problems,
                                format!("{loc} has fewer correct answers than minSelections"),
                                sec_path,
                            );
                        }
                    }
                }
            }
        }
    }

    // reorderSentence subset + acceptedAnswers token permutation (`course_cli.py:1235-1264`)
    if rt == "reorderSentence" {
        if let (Some(scr), Some(cor)) = (
            obj.get("scrambled").and_then(Value::as_array),
            obj.get("correct").and_then(Value::as_array),
        ) {
            if scr.iter().all(Value::is_string) && cor.iter().all(Value::is_string) {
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
                if let Some(accepted) = obj.get("acceptedAnswers").and_then(Value::as_array) {
                    if accepted.iter().all(Value::is_string) {
                        let mut sorted_cor: Vec<&str> =
                            cor.iter().filter_map(Value::as_str).collect();
                        sorted_cor.sort_unstable();
                        for ans in accepted.iter().filter_map(Value::as_str) {
                            let mut ans_toks: Vec<&str> = ans.split_whitespace().collect();
                            ans_toks.sort_unstable();
                            if ans_toks != sorted_cor {
                                err(
                                    problems,
                                    format!(
                                        "{loc} acceptedAnswer must use the same word tokens as correct"
                                    ),
                                    sec_path,
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

// =========================================================================
// LINT (100% parity with tool/course_cli.py:cmd_lint)
// =========================================================================

fn lint_bundle_impl(
    bundle: &CourseBundle,
    course_dir: Option<&Path>,
    problems: &mut Vec<Problem>,
) {
    let vocab_ids: HashSet<&str> = bundle.vocab.iter().map(|w| w.id.as_str()).collect();
    let expr_ids: HashSet<&str> = bundle.expressions.iter().map(|e| e.id.as_str()).collect();
    let grammar_ids: HashSet<&str> = bundle
        .grammar_points
        .iter()
        .map(|g| g.id.as_str())
        .collect();

    let mut referenced_words: HashSet<String> = HashSet::new();
    let mut referenced_exprs: HashSet<String> = HashSet::new();
    let mut referenced_grammars: HashSet<String> = HashSet::new();
    let mut referenced_audio: BTreeMap<String, BTreeSet<(String, bool)>> = BTreeMap::new();

    for sec in &bundle.sections {
        for unit in &sec.units {
            for lesson in &unit.lessons {
                let loc = format!("{}/{}/{}", sec.id, unit.id, lesson.id);
                let refs = lesson.collect_resource_refs();
                referenced_words.extend(refs.words);
                referenced_exprs.extend(refs.expressions);
                referenced_grammars.extend(refs.grammar_points);

                let listening = is_listening_lesson(lesson);
                let mut audio_refs = BTreeSet::new();
                collect_audio_assets_in_value(
                    &Value::Object(lesson.content.clone()),
                    &mut audio_refs,
                );
                for asset in audio_refs {
                    referenced_audio
                        .entry(asset)
                        .or_default()
                        .insert((loc.clone(), listening));
                }
            }
        }
    }

    // 1. Lint vocab & expressions (`_lint_entries`)
    lint_vocab_or_expr_entries(
        bundle
            .vocab
            .iter()
            .map(|w| {
                (
                    w.id.as_str(),
                    w.term.as_str(),
                    w.translation.as_str(),
                    w.tags.as_slice(),
                    w.extra.get("pos").and_then(Value::as_str),
                )
            }),
        "word",
        "vocab.json",
        &referenced_words,
        problems,
    );
    lint_vocab_or_expr_entries(
        bundle
            .expressions
            .iter()
            .map(|e| {
                (
                    e.id.as_str(),
                    e.term.as_str(),
                    e.translation.as_str(),
                    e.tags.as_slice(),
                    None,
                )
            }),
        "expression",
        "expressions.json",
        &referenced_exprs,
        problems,
    );

    // 2. Grammar points lint (`course_cli.py:1973-1989`)
    for g in &bundle.grammar_points {
        if g.title.trim().is_empty() {
            err(
                problems,
                format!("grammar point {} has empty title", g.id),
                "grammar_points.json",
            );
        }
        if !g.id.is_empty() && !referenced_grammars.contains(&g.id) {
            warn(
                problems,
                format!("grammar point {} is not referenced by any lesson", g.id),
                "grammar_points.json",
            );
        }
        for eid in &g.example_expression_ids {
            if !eid.is_empty() && !expr_ids.contains(eid.as_str()) {
                err(
                    problems,
                    format!("grammar point {} references missing expressionId {eid}", g.id),
                    "grammar_points.json",
                );
            }
        }
    }

    // 3. Per-lesson pedagogy & dangling references (`course_cli.py:1992-2032`)
    for sec in &bundle.sections {
        let level = sec
            .level
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("A1");
        for unit in &sec.units {
            for lesson in &unit.lessons {
                let loc = format!("{}/{}/{}", sec.id, unit.id, lesson.id);
                for finding in evaluate_lesson_pedagogy(lesson, level, &bundle.vocab) {
                    let level_enum = if finding.severity == "error" {
                        ProblemLevel::Error
                    } else {
                        ProblemLevel::Warning
                    };
                    problems.push(Problem {
                        level: level_enum,
                        message: format!("{} [{loc}]", finding.message),
                        path: format!("section:{}/unit:{}/lesson:{}/{}", sec.id, unit.id, lesson.id, finding.code),
                    });
                }

                let refs = lesson.collect_resource_refs();
                for wid in refs.words {
                    if !wid.is_empty() && !vocab_ids.contains(wid.as_str()) {
                        err(
                            problems,
                            format!("Dangling wordId {wid} in {loc}"),
                            format!("section:{}/unit:{}/lesson:{}", sec.id, unit.id, lesson.id),
                        );
                    }
                }
                for eid in refs.expressions {
                    if !eid.is_empty() && !expr_ids.contains(eid.as_str()) {
                        err(
                            problems,
                            format!("Dangling expressionId {eid} in {loc}"),
                            format!("section:{}/unit:{}/lesson:{}", sec.id, unit.id, lesson.id),
                        );
                    }
                }
                for gid in refs.grammar_points {
                    if !gid.is_empty() && !grammar_ids.contains(gid.as_str()) {
                        err(
                            problems,
                            format!("Dangling grammarPointId {gid} in {loc}"),
                            format!("section:{}/unit:{}/lesson:{}", sec.id, unit.id, lesson.id),
                        );
                    }
                }
            }
        }
    }

    // 4. Audio asset lint (`course_cli.py:2036-2085`)
    for (asset, locations) in &referenced_audio {
        if is_internal_media_uri(asset) {
            continue;
        }
        if asset.contains("://") {
            let locs: Vec<&str> = locations.iter().map(|(l, _)| l.as_str()).collect();
            err(
                problems,
                format!(
                    "Disallowed external URL audioAsset '{asset}' (referenced in {}; only relative paths, anki://, or turnapack:// are allowed)",
                    locs.join(", ")
                ),
                "",
            );
            continue;
        }
        if vocab_ids.contains(asset.as_str()) || expr_ids.contains(asset.as_str()) {
            continue;
        }
        let norm = asset.replace('\\', "/");
        if norm.starts_with("media/") {
            if let Some(dir) = course_dir {
                if resolve_course_asset_path(dir, &bundle.index.language, &norm).is_none() {
                    let locs: Vec<&str> = locations.iter().map(|(l, _)| l.as_str()).collect();
                    warn(
                        problems,
                        format!(
                            "Missing audio file for listening asset '{asset}' (referenced in {})",
                            locs.join(", ")
                        ),
                        "",
                    );
                }
            }
            continue;
        }

        let listening_locs: Vec<&str> = locations
            .iter()
            .filter(|(_, is_l)| *is_l)
            .map(|(l, _)| l.as_str())
            .collect();
        let non_listening_locs: Vec<&str> = locations
            .iter()
            .filter(|(_, is_l)| !*is_l)
            .map(|(l, _)| l.as_str())
            .collect();

        if !non_listening_locs.is_empty() {
            err(
                problems,
                format!(
                    "audioAsset '{asset}' referenced outside a listening lesson: {}",
                    non_listening_locs.join(", ")
                ),
                "",
            );
            continue;
        }
        if listening_locs.is_empty() {
            continue;
        }
        if let Some(dir) = course_dir {
            if resolve_course_asset_path(dir, &bundle.index.language, asset).is_none() {
                warn(
                    problems,
                    format!(
                        "Missing audio file for listening asset '{asset}' (referenced in {})",
                        listening_locs.join(", ")
                    ),
                    "",
                );
            }
        }
    }
}

fn lint_vocab_or_expr_entries<'a>(
    entries: impl Iterator<Item = (&'a str, &'a str, &'a str, &'a [String], Option<&'a str>)>,
    kind: &str,
    path: &str,
    referenced_ids: &HashSet<String>,
    problems: &mut Vec<Problem>,
) {
    let mut terms: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut translations: BTreeMap<&str, Vec<&str>> = BTreeMap::new();

    for (eid, term, translation, tags, pos_opt) in entries {
        if term.trim().is_empty() {
            err(problems, format!("{kind} {eid} has empty term"), path);
        } else {
            terms.entry(term).or_default().push(eid);
        }
        if translation.trim().is_empty() {
            err(
                problems,
                format!("{kind} {eid} has empty translation"),
                path,
            );
        } else {
            translations.entry(translation).or_default().push(eid);
        }
        if kind == "word" {
            if let Some(pos) = pos_opt {
                if !pos.is_empty() && !POS_TAGS.contains(&pos) {
                    warn(
                        problems,
                        format!(
                            "word {eid} has unknown pos '{pos}' (expected one of: {})",
                            POS_TAGS.join(", ")
                        ),
                        path,
                    );
                }
            }
        }
        if tags.is_empty() {
            warn(problems, format!("{kind} {eid} has no tags"), path);
        }
        for tag in tags {
            if !ALLOWED_TAGS.contains(&tag.as_str()) {
                warn(
                    problems,
                    format!("{kind} {eid} has unknown tag '{tag}'"),
                    path,
                );
            }
        }
        if !eid.is_empty() && !referenced_ids.contains(eid) {
            warn(
                problems,
                format!("{kind} {eid} is not referenced by any lesson"),
                path,
            );
        }
    }

    for (term, ids) in terms {
        if ids.len() > 1 {
            warn(
                problems,
                format!("Duplicate {kind} term '{term}' across ids: {}", ids.join(", ")),
                path,
            );
        }
    }
    for (tr, ids) in translations {
        if ids.len() > 1 {
            warn(
                problems,
                format!(
                    "Duplicate {kind} translation '{tr}' across ids: {}",
                    ids.join(", ")
                ),
                path,
            );
        }
    }
}
