//! Course-level read-only health audit + repair worklist + section quality scoring.
//!
//! Mirrors the retired Python editor & `content_quality.py` spiral/reading/quality checks.
//! Never writes to disk and never calls any LLM.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;

use crate::model::{value_contains_str, CourseBundle, Lesson, Section, VocabEntry};
use crate::pedagogy::{build_vocab_role_map, count_lesson_pedagogy_warnings, VocabRoleMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HealthSeverity {
    Error,
    Warning,
    Info,
}

impl HealthSeverity {
    pub fn as_str(self) -> &'static str {
        match self {
            HealthSeverity::Error => "error",
            HealthSeverity::Warning => "warning",
            HealthSeverity::Info => "info",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            HealthSeverity::Error => "错误",
            HealthSeverity::Warning => "警告",
            HealthSeverity::Info => "提示",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthFinding {
    pub finding_id: String,
    pub kind: String,
    pub kind_label: String,
    pub severity: HealthSeverity,
    pub title: String,
    pub detail: String,
    pub section_id: String,
    pub unit_id: String,
    pub lesson_id: String,
    pub action_id: String,
    pub scope: BTreeMap<String, String>,
    pub estimated_calls: usize,
    pub needs_confirm: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairStep {
    pub step_id: String,
    pub action_id: String,
    pub title: String,
    pub section_id: String,
    pub unit_id: String,
    pub lesson_id: String,
    pub finding_ids: Vec<String>,
    pub scope: BTreeMap<String, String>,
    pub estimated_calls: usize,
    pub needs_confirm: bool,
}

/// Returns true if a health finding kind represents authoring completion progress
/// (vs technical/pedagogical/resource issues), matching `course_health_service.py`.
pub fn is_completion_finding(kind: &str) -> bool {
    matches!(
        kind,
        "empty_lesson" | "section_planned" | "reading_empty" | "listening_empty_phase"
    )
}

/// Human-readable action label for a repair step's `action_id`.
pub fn action_title(action_id: &str) -> &'static str {
    match action_id {
        "lesson.fill_empty" => "AI 填充空课时",
        "reading.passages_gen" => "AI 生成阅读短文",
        "unit.spiral_vocab" => "AI 补充词汇螺旋复现",
        "listening.fill_gaps" => "AI 补齐听力音频配置",
        "listening.transcript_gap" => "AI 补齐听力文本",
        "section.edit" => "AI 优化本章节",
        "quality.campaign_worst_n" => "进入质量专项战役",
        "resource.resolve_term_conflicts" => "打开词条冲突仲裁",
        "resource.dedupe_suggest" => "打开资源库查重合并",
        "validate.open_and_fix" => "打开校验面板并修复",
        _ => "定位到节点",
    }
}

/// Structured audit report separating completion findings from technical findings.
#[derive(Debug, Clone)]
pub struct HealthAuditSummary {
    pub scanned_at: String,
    pub findings: Vec<HealthFinding>,
    pub completion_findings: Vec<HealthFinding>,
    pub technical_findings: Vec<HealthFinding>,
    pub steps: Vec<RepairStep>,
    pub total_sections: usize,
    pub completed_sections: usize,
}

pub fn audit_course_summary(
    bundle: &CourseBundle,
    max_findings: usize,
    max_steps: usize,
) -> HealthAuditSummary {
    let (findings, completed_sections, _section_quality_means) =
        audit_course_impl(bundle, max_findings);
    let completion_findings: Vec<HealthFinding> = findings
        .iter()
        .filter(|f| is_completion_finding(&f.kind))
        .cloned()
        .collect();
    let technical_findings: Vec<HealthFinding> = findings
        .iter()
        .filter(|f| !is_completion_finding(&f.kind))
        .cloned()
        .collect();
    let steps = build_repair_plan(&findings, max_steps);
    let total_sections = bundle.sections.len();
    HealthAuditSummary {
        scanned_at: chrono::Local::now().format("%H:%M:%S").to_string(),
        findings,
        completion_findings,
        technical_findings,
        steps,
        total_sections,
        completed_sections,
    }
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "empty_lesson" => "空课",
        "spiral_gap" => "螺旋缺口",
        "reading_empty" => "阅读空段",
        "listening_audio_gap" => "听力缺音频",
        "listening_transcript_gap" => "听力缺文本",
        "listening_empty_phase" => "听力空阶段",
        "low_quality" => "低质章节",
        "grammar_uncovered" => "语法未覆盖",
        "duplicate_term" => "重复词条",
        "term_conflict" => "词条冲突",
        "prereq_invalid" => "前置依赖异常",
        "prereq_cycle" => "前置依赖循环",
        "read_aloud_empty_target" => "跟读缺目标句",
        "section_planned" => "待施工章节",
        _ => "其他",
    }
}

fn action_rank(action_id: &str) -> usize {
    match action_id {
        "lesson.fill_empty" => 10,
        "reading.passages_gen" => 20,
        "unit.spiral_vocab" => 30,
        "listening.fill_gaps" => 40,
        "listening.transcript_gap" => 50,
        "section.edit" | "quality.campaign_worst_n" => 60,
        "resource.resolve_term_conflicts" => 70,
        "resource.dedupe_suggest" => 80,
        _ => 90,
    }
}

fn action_cost_and_confirm(action_id: &str) -> (usize, bool) {
    match action_id {
        "lesson.fill_empty"
        | "reading.passages_gen"
        | "unit.spiral_vocab"
        | "listening.fill_gaps"
        | "listening.transcript_gap"
        | "section.edit"
        | "quality.campaign_worst_n" => (1, true),
        "resource.resolve_term_conflicts" | "resource.dedupe_suggest" => (0, true),
        _ => (0, false),
    }
}

struct FindingArgs<'a> {
    kind: &'a str,
    severity: HealthSeverity,
    section_id: &'a str,
    unit_id: &'a str,
    lesson_id: &'a str,
    title: String,
    detail: String,
    action_id: &'a str,
}

fn make_finding(a: FindingArgs<'_>) -> HealthFinding {
    let mut scope = BTreeMap::new();
    if !a.section_id.is_empty() {
        scope.insert("section_id".to_string(), a.section_id.to_string());
    }
    if !a.unit_id.is_empty() {
        scope.insert("unit_id".to_string(), a.unit_id.to_string());
    }
    if !a.lesson_id.is_empty() {
        scope.insert("lesson_id".to_string(), a.lesson_id.to_string());
    }
    let (estimated_calls, needs_confirm) = action_cost_and_confirm(a.action_id);
    HealthFinding {
        finding_id: format!("{}:{}:{}:{}", a.kind, a.section_id, a.unit_id, a.lesson_id),
        kind: a.kind.to_string(),
        kind_label: kind_label(a.kind).to_string(),
        severity: a.severity,
        title: a.title,
        detail: a.detail,
        section_id: a.section_id.to_string(),
        unit_id: a.unit_id.to_string(),
        lesson_id: a.lesson_id.to_string(),
        action_id: a.action_id.to_string(),
        scope,
        estimated_calls,
        needs_confirm,
    }
}

/// Zero-allocation visitor over every interaction JSON object in a lesson across all container shapes.
pub(crate) fn for_each_lesson_interaction<'a>(lesson: &'a Lesson, mut f: impl FnMut(&'a Value)) {
    let obj = &lesson.content;
    for key in ["subLessons", "stages", "listeningPhases"] {
        if let Some(arr) = obj.get(key).and_then(Value::as_array) {
            for container in arr {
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
    if let Some(items) = obj.get("items").and_then(Value::as_array) {
        for item in items {
            f(item);
        }
    }
    if let Some(items) = obj.get("questions").and_then(Value::as_array) {
        for item in items {
            f(item);
        }
    }
}

/// Collect every interaction JSON object in a lesson across all container shapes.
pub fn iter_lesson_interactions(lesson: &Lesson) -> Vec<&Value> {
    let mut out = Vec::new();
    for_each_lesson_interaction(lesson, |item| out.push(item));
    out
}

/// Turkish-aware folding appended directly into `out` (mirrors `grading::fold_turkish`)
/// to avoid per-field temporary `String` allocations.
fn fold_turkish_into(value: &str, out: &mut String) {
    out.reserve(value.len());
    for ch in value.chars() {
        let code = ch as u32;
        if (0x0300..=0x036F).contains(&code) {
            continue;
        }
        match code {
            0x0130 | 0x0049 | 0x0131 => out.push('i'),
            0x00C2 | 0x00E2 => out.push('a'),
            0x00CE | 0x00EE => out.push('i'),
            0x00DB | 0x00FB => out.push('u'),
            _ => {
                for lc in ch.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
}

fn is_placeholder_text(s: &str) -> bool {
    let t = s.trim();
    t.is_empty()
        || matches!(t, "..." | "…" | "[待补]" | "待补")
        || t.eq_ignore_ascii_case("tbd")
        || t.eq_ignore_ascii_case("todo")
        || t.contains("[待补]")
}

fn contains_word_boundary(corpus: &str, folded_needle: &str) -> bool {
    if folded_needle.chars().count() <= 2 {
        return false;
    }
    let mut start_from = 0;
    while let Some(rel) = corpus[start_from..].find(folded_needle) {
        let start = start_from + rel;
        let end = start + folded_needle.len();
        let before_ok = start == 0
            || !corpus[..start]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric);
        let after_ok = end == corpus.len()
            || !corpus[end..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric);
        if before_ok && after_ok {
            return true;
        }
        if let Some(ch) = corpus[start..].chars().next() {
            start_from = start + ch.len_utf8();
        } else {
            break;
        }
    }
    false
}

#[inline]
fn mcq_options_good(opts: &[Value]) -> bool {
    if opts.len() < 3 {
        return false;
    }
    for v in opts {
        let Some(s) = v.as_str() else {
            return false;
        };
        if s.trim().is_empty() {
            return false;
        }
    }
    if opts.len() <= 8 {
        for (i, a_val) in opts.iter().enumerate() {
            let a = a_val.as_str().unwrap().trim();
            for b_val in &opts[i + 1..] {
                let b = b_val.as_str().unwrap().trim();
                if a.chars()
                    .flat_map(char::to_lowercase)
                    .eq(b.chars().flat_map(char::to_lowercase))
                {
                    return false;
                }
            }
        }
        true
    } else {
        let mut uniq: HashSet<String> = HashSet::with_capacity(opts.len());
        for v in opts {
            let s = v.as_str().unwrap().trim().to_lowercase();
            if !uniq.insert(s) {
                return false;
            }
        }
        true
    }
}

/// Incremental accumulator for deterministic section quality scoring (`0.0..=1.0`),
/// shared by `compute_section_quality_mean_with_roles`, `audit_section_fused`, and `OverviewStats::compute`.
#[derive(Default)]
pub(crate) struct SectionQualityAcc<'a> {
    pub total_lessons: usize,
    pub non_empty_lessons: usize,
    pub total_items: usize,
    pub rts: HashSet<&'a str>,
    pub mcq_total: usize,
    pub mcq_good: usize,
    pub audio_needed: usize,
    pub audio_ok: usize,
    pub hygiene_issues: usize,
    pub pedagogy_warnings: usize,
    pub has_guide_pages: bool,
}

impl<'a> SectionQualityAcc<'a> {
    #[inline]
    pub(crate) fn feed_lesson_meta(
        &mut self,
        lesson: &'a Lesson,
        lesson_empty: bool,
        level: &str,
        role_map: &VocabRoleMap,
    ) {
        self.total_lessons += 1;
        if !lesson_empty {
            self.non_empty_lessons += 1;
        }
        if let Some(pages) = lesson.content.get("pages").and_then(Value::as_array) {
            if !pages.is_empty() {
                self.has_guide_pages = true;
            }
            if pages.iter().any(|pg| value_contains_str(pg, "[待补]")) {
                self.hygiene_issues += 1;
            }
        }
        self.pedagogy_warnings += count_lesson_pedagogy_warnings(lesson, level, role_map);
        if let Some(phases) = lesson
            .content
            .get("listeningPhases")
            .and_then(Value::as_array)
        {
            for ph in phases {
                let pt = ph.get("type").and_then(Value::as_str).unwrap_or("");
                if matches!(pt, "dialogue" | "summary") {
                    self.audio_needed += 1;
                    let has_a = ph
                        .get("audioAsset")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.trim().is_empty());
                    let has_t = ph
                        .get("transcript")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.trim().is_empty());
                    if has_a && has_t {
                        self.audio_ok += 1;
                    }
                }
            }
        }
    }

    #[inline]
    pub(crate) fn feed_interaction(&mut self, item: &'a Value) {
        self.total_items += 1;
        let rt = item
            .get("runtimeType")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !rt.is_empty() {
            self.rts.insert(rt);
        } else {
            self.hygiene_issues += 1;
        }
        if matches!(rt, "multipleChoice" | "listenAndPick" | "readingMcq") {
            self.mcq_total += 1;
            if let Some(opts) = item.get("options").and_then(Value::as_array) {
                if mcq_options_good(opts) {
                    self.mcq_good += 1;
                }
            }
        }
        if matches!(rt, "listenAndPick" | "typeTheWord") {
            self.audio_needed += 1;
            if item
                .get("audioAsset")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
            {
                self.audio_ok += 1;
            }
        }
        if value_contains_str(item, "[待补]") {
            self.hygiene_issues += 1;
        }
    }

    pub(crate) fn finish(&self, section_has_units: bool) -> f32 {
        if !section_has_units || self.total_lessons == 0 {
            return 1.0;
        }
        let coverage = self.non_empty_lessons as f32 / self.total_lessons as f32;
        let diversity = (self.rts.len() as f32 / 4.0).min(1.0);
        let distractors = if self.mcq_total == 0 {
            1.0
        } else {
            self.mcq_good as f32 / self.mcq_total as f32
        };
        let audio_ready = if self.audio_needed == 0 {
            1.0
        } else {
            self.audio_ok as f32 / self.audio_needed as f32
        };
        let hygiene = if self.total_items == 0 {
            if self.has_guide_pages && self.hygiene_issues == 0 {
                1.0
            } else if self.has_guide_pages {
                (1.0 - self.hygiene_issues as f32 * 0.25).max(0.0)
            } else {
                0.0
            }
        } else {
            (1.0 - (self.hygiene_issues as f32 / self.total_items as f32)).max(0.0)
        };
        let ped_score = (1.0
            - (self.pedagogy_warnings as f32 / (self.total_lessons * 3).max(1) as f32))
            .max(0.0);

        ((coverage + diversity + distractors + audio_ready + hygiene + ped_score) / 6.0)
            .clamp(0.0, 1.0)
    }
}

/// Fast, deterministic section quality score in `0.0..=1.0` used by `health.rs` and `stats.rs`.
pub fn compute_section_quality_mean(section: &Section, vocab: &[VocabEntry]) -> f32 {
    let role_map = build_vocab_role_map(vocab);
    compute_section_quality_mean_with_roles(section, &role_map)
}

/// Batch-friendly variant of `compute_section_quality_mean` reusing a prebuilt `VocabRoleMap`.
pub fn compute_section_quality_mean_with_roles(section: &Section, role_map: &VocabRoleMap) -> f32 {
    if section.units.is_empty() {
        return 1.0;
    }
    let mut acc = SectionQualityAcc::default();
    let level = section.level.as_deref().unwrap_or("A1");

    for u in &section.units {
        for l in &u.lessons {
            acc.feed_lesson_meta(l, l.is_empty(), level, role_map);
            for_each_lesson_interaction(l, |item| acc.feed_interaction(item));
        }
    }

    acc.finish(true)
}

#[inline]
fn feed_item_practice_corpus<'a>(
    item: &'a Value,
    g_idx: usize,
    last_seen_id: &mut HashMap<&'a str, usize>,
    text_buf: &mut String,
) {
    if let Some(wid) = item.get("wordId").and_then(Value::as_str) {
        if !wid.is_empty() {
            last_seen_id.insert(wid, g_idx);
        }
    }
    for key in [
        "prompt",
        "sentence",
        "source",
        "expected",
        "expectedAnswer",
        "answer",
        "answerText",
        "targetText",
        "statement",
        "transcript",
    ] {
        if let Some(s) = item.get(key).and_then(Value::as_str) {
            text_buf.push(' ');
            fold_turkish_into(s, text_buf);
        }
    }
    for key in [
        "options",
        "choices",
        "scrambled",
        "correct",
        "acceptedAnswers",
    ] {
        if let Some(arr) = item.get(key).and_then(Value::as_array) {
            for s in arr.iter().filter_map(Value::as_str) {
                text_buf.push(' ');
                fold_turkish_into(s, text_buf);
            }
        }
    }
}

struct SectionAuditOut<'a> {
    completed: bool,
    quality_mean: f32,
    referenced_grammar: HashSet<&'a str>,
    lesson_loc: Vec<(&'a str, &'a str, &'a str, &'a Lesson)>,
    findings: Vec<HealthFinding>,
}

fn audit_section_fused_local<'a>(
    section: &'a Section,
    role_map: &VocabRoleMap,
    vocab_map: &HashMap<&'a str, &'a str>,
) -> SectionAuditOut<'a> {
    let mut referenced_grammar = HashSet::new();
    let mut lesson_loc = Vec::new();
    let mut findings = Vec::new();
    let (completed, quality_mean) = audit_section_fused(
        section,
        role_map,
        vocab_map,
        &mut referenced_grammar,
        &mut lesson_loc,
        &mut findings,
    );
    SectionAuditOut {
        completed,
        quality_mean,
        referenced_grammar,
        lesson_loc,
        findings,
    }
}

fn audit_section_fused<'a>(
    section: &'a Section,
    role_map: &VocabRoleMap,
    vocab_map: &HashMap<&'a str, &'a str>,
    referenced_grammar: &mut HashSet<&'a str>,
    lesson_loc: &mut Vec<(&'a str, &'a str, &'a str, &'a Lesson)>,
    out: &mut Vec<HealthFinding>,
) -> (bool, f32) {
    let sid = section.id.as_str();
    if sid.is_empty() {
        let mut has_non_empty = false;
        let mut quality_acc = SectionQualityAcc::default();
        let level = section.level.as_deref().unwrap_or("A1");
        for u in &section.units {
            for l in &u.lessons {
                let lesson_empty = l.is_empty();
                if !has_non_empty && !lesson_empty {
                    has_non_empty = true;
                }
                quality_acc.feed_lesson_meta(l, lesson_empty, level, role_map);
                if !l.id.is_empty() {
                    lesson_loc.push((l.id.as_str(), sid, u.id.as_str(), l));
                }
                if let Some(arr) = l
                    .content
                    .get("linkedGrammarPointIds")
                    .and_then(Value::as_array)
                {
                    for id in arr.iter().filter_map(Value::as_str) {
                        if !id.is_empty() {
                            referenced_grammar.insert(id);
                        }
                    }
                }
                for_each_lesson_interaction(l, |item| {
                    quality_acc.feed_interaction(item);
                    if let Some(gid) = item.get("grammarPointId").and_then(Value::as_str) {
                        if !gid.is_empty() {
                            referenced_grammar.insert(gid);
                        }
                    }
                });
            }
        }
        let q_mean = quality_acc.finish(!section.units.is_empty());
        return (!section.units.is_empty() && has_non_empty, q_mean);
    }

    if section.units.is_empty() {
        out.push(make_finding(FindingArgs {
            kind: "section_planned",
            severity: HealthSeverity::Info,
            section_id: sid,
            unit_id: "",
            lesson_id: "",
            title: format!(
                "待施工章节：{}",
                if section.name.is_empty() {
                    sid
                } else {
                    &section.name
                }
            ),
            detail: "该章节尚无单元或课时；属于课程完成度提示，不是技术校验错误。".to_string(),
            action_id: "",
        }));
        return (false, 1.0);
    }

    let mut missing_audio_count = 0usize;
    let mut missing_transcript_count = 0usize;
    let mut missing_audio_gaps: Vec<String> = Vec::new();
    let mut missing_transcript_gaps: Vec<String> = Vec::new();
    let mut empty_phase_count = 0usize;

    struct FlatLessonSpiral<'b> {
        intro_words: BTreeSet<&'b str>,
        corpus_text: String,
    }
    let total_lessons_hint: usize = section.units.iter().map(|u| u.lessons.len()).sum();
    let mut flat_lessons: Vec<FlatLessonSpiral<'a>> = Vec::with_capacity(total_lessons_hint);
    let mut last_seen_id: HashMap<&'a str, usize> = HashMap::new();
    let mut last_seen_token: HashMap<String, usize> = HashMap::new();
    let mut quality_acc = SectionQualityAcc::default();
    let level = section.level.as_deref().unwrap_or("A1");
    let mut g_idx_build = 0usize;

    // Single fused pass over all units & lessons in this section:
    // collects spiral corpora, quality metrics, grammar refs, lesson_loc, and per-lesson/interaction findings.
    for unit in &section.units {
        let uid = unit.id.as_str();
        for lesson in &unit.lessons {
            let lid = lesson.id.as_str();
            let lname = if lesson.name.is_empty() {
                lid
            } else {
                &lesson.name
            };
            let lesson_empty = lesson.is_empty();

            quality_acc.feed_lesson_meta(lesson, lesson_empty, level, role_map);

            if !lid.is_empty() {
                lesson_loc.push((lid, sid, uid, lesson));
            }

            if let Some(arr) = lesson
                .content
                .get("linkedGrammarPointIds")
                .and_then(Value::as_array)
            {
                for id in arr.iter().filter_map(Value::as_str) {
                    if !id.is_empty() {
                        referenced_grammar.insert(id);
                    }
                }
            }

            let mut intro_in_this_lesson: BTreeSet<&'a str> = BTreeSet::new();
            let mut corpus_text = String::new();

            if let Some(rp) = lesson
                .content
                .get("readingPassage")
                .and_then(Value::as_object)
            {
                if let Some(wfm) = rp.get("wordFormMap").and_then(Value::as_object) {
                    for target in wfm.values().filter_map(Value::as_str) {
                        last_seen_id.insert(target, g_idx_build);
                    }
                }
                if let Some(linked) = rp.get("linkedWordIds").and_then(Value::as_array) {
                    for wid in linked.iter().filter_map(Value::as_str) {
                        last_seen_id.insert(wid, g_idx_build);
                    }
                }
                if let Some(paras) = rp.get("paragraphs").and_then(Value::as_array) {
                    for p in paras.iter().filter_map(Value::as_str) {
                        corpus_text.push(' ');
                        fold_turkish_into(p, &mut corpus_text);
                    }
                }
            }

            let run_lesson_checks = !lid.is_empty();
            if run_lesson_checks {
                // Reading empty / placeholder passage check (runs BEFORE empty_lesson skip!)
                if lesson.template.as_deref() == Some("reading") {
                    let rp = lesson
                        .content
                        .get("readingPassage")
                        .and_then(Value::as_object);
                    let title_ok = rp
                        .and_then(|o| o.get("title"))
                        .and_then(Value::as_str)
                        .is_some_and(|s| !is_placeholder_text(s));
                    let para_ok = rp
                        .and_then(|o| o.get("paragraphs"))
                        .and_then(Value::as_array)
                        .is_some_and(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .any(|s| !is_placeholder_text(s))
                        });
                    if !title_ok || !para_ok {
                        out.push(make_finding(FindingArgs {
                            kind: "reading_empty",
                            severity: HealthSeverity::Warning,
                            section_id: sid,
                            unit_id: uid,
                            lesson_id: lid,
                            title: format!("阅读空段：{lname}"),
                            detail:
                                "阅读课缺少非占位标题或正文段落（readingPassage.title / paragraphs）。"
                                    .to_string(),
                            action_id: "reading.passages_gen",
                        }));
                    }
                }

                if lesson_empty {
                    out.push(make_finding(FindingArgs {
                        kind: "empty_lesson",
                        severity: HealthSeverity::Warning,
                        section_id: sid,
                        unit_id: uid,
                        lesson_id: lid,
                        title: format!("空课：{lname}"),
                        detail: "该课没有任何题目或页面内容。可在编辑器中套用预设或使用 AI 填充。"
                            .to_string(),
                        action_id: "lesson.fill_empty",
                    }));
                } else if let Some(phases) = lesson
                    .content
                    .get("listeningPhases")
                    .and_then(Value::as_array)
                {
                    for phase in phases {
                        let ptype = phase.get("type").and_then(Value::as_str).unwrap_or("");
                        let pid = phase.get("id").and_then(Value::as_str).unwrap_or(ptype);
                        let items = phase.get("items").and_then(Value::as_array);
                        let has_audio = phase
                            .get("audioAsset")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.trim().is_empty());
                        let has_transcript = phase
                            .get("transcript")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.trim().is_empty());
                        if matches!(ptype, "dialogue" | "summary" | "main") {
                            if !has_audio {
                                missing_audio_count += 1;
                                missing_audio_gaps.push(format!("{lid}:{pid}"));
                            } else if !has_transcript {
                                missing_transcript_count += 1;
                                missing_transcript_gaps.push(format!("{lid}:{pid}"));
                            }
                        }
                        if ptype != "summary" && items.is_none_or(Vec::is_empty) {
                            empty_phase_count += 1;
                        }
                    }
                }
            }

            let run_interaction_checks = run_lesson_checks && !lesson_empty;
            for_each_lesson_interaction(lesson, |item| {
                quality_acc.feed_interaction(item);

                if let Some(gid) = item.get("grammarPointId").and_then(Value::as_str) {
                    if !gid.is_empty() {
                        referenced_grammar.insert(gid);
                    }
                }

                let rt = item
                    .get("runtimeType")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if rt == "showWord" {
                    if let Some(wid) = item.get("wordId").and_then(Value::as_str) {
                        if !wid.is_empty() {
                            intro_in_this_lesson.insert(wid);
                        }
                    }
                } else {
                    feed_item_practice_corpus(
                        item,
                        g_idx_build,
                        &mut last_seen_id,
                        &mut corpus_text,
                    );
                }

                if run_interaction_checks {
                    let iid = item.get("id").and_then(Value::as_str).unwrap_or("未编号");
                    match rt {
                        "readAloud" => {
                            let target = item
                                .get("targetText")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim();
                            if target.is_empty() {
                                out.push(make_finding(FindingArgs {
                                    kind: "read_aloud_empty_target",
                                    severity: HealthSeverity::Warning,
                                    section_id: sid,
                                    unit_id: uid,
                                    lesson_id: lid,
                                    title: format!("跟读缺目标句：{lname}（题 {iid}）"),
                                    detail: "跟读练习缺少 targetText，移动端将无法朗读与打分比对。"
                                        .to_string(),
                                    action_id: "",
                                }));
                            }
                        }
                        "listenAndPick" | "typeTheWord" | "listenOnly" => {
                            let has_a = item
                                .get("audioAsset")
                                .and_then(Value::as_str)
                                .is_some_and(|s| !s.trim().is_empty());
                            let has_t = item
                                .get("transcript")
                                .and_then(Value::as_str)
                                .is_some_and(|s| !s.trim().is_empty());
                            if !has_a {
                                missing_audio_count += 1;
                                missing_audio_gaps.push(format!("{lid}:{iid}"));
                            } else if !has_t {
                                missing_transcript_count += 1;
                                missing_transcript_gaps.push(format!("{lid}:{iid}"));
                            }
                        }
                        _ => {}
                    }
                }
            });

            for tok in corpus_text.split(|c: char| !c.is_alphanumeric()) {
                if tok.chars().count() > 2 {
                    if let Some(slot) = last_seen_token.get_mut(tok) {
                        *slot = g_idx_build;
                    } else {
                        last_seen_token.insert(tok.to_string(), g_idx_build);
                    }
                }
            }

            flat_lessons.push(FlatLessonSpiral {
                intro_words: intro_in_this_lesson,
                corpus_text,
            });
            g_idx_build += 1;
        }
    }

    // Section-wide spiral reinforcement check with O(1) lookup for single-word terms
    // and constituent-anchor pruned word-boundary fallback for multi-word terms.
    let total_flat = flat_lessons.len();
    let mut global_cursor = 0usize;
    let mut folded_buf = String::new();
    let mut unsurfaced: Vec<&'a str> = Vec::new();
    let mut unsurfaced_set: HashSet<&'a str> = HashSet::new();

    for unit in &section.units {
        let uid = unit.id.as_str();
        let unit_start = global_cursor;
        let unit_end = unit_start + unit.lessons.len();
        global_cursor = unit_end;

        unsurfaced.clear();
        unsurfaced_set.clear();
        for g_idx in unit_start..unit_end {
            let intro_set = &flat_lessons[g_idx].intro_words;
            if intro_set.is_empty() {
                continue;
            }
            let min_required_idx = if g_idx + 1 < total_flat {
                g_idx + 1
            } else {
                g_idx
            };
            for &wid in intro_set {
                let id_ok = last_seen_id
                    .get(wid)
                    .is_some_and(|&last_i| last_i >= min_required_idx);
                let reinforced = if id_ok {
                    true
                } else if let Some(&raw_term) = vocab_map.get(wid) {
                    folded_buf.clear();
                    fold_turkish_into(raw_term.trim(), &mut folded_buf);
                    if folded_buf.chars().count() <= 2 {
                        false
                    } else if folded_buf.chars().all(char::is_alphanumeric) {
                        last_seen_token
                            .get(folded_buf.as_str())
                            .is_some_and(|&last_i| last_i >= min_required_idx)
                    } else {
                        let mut upper_bound = total_flat.saturating_sub(1);
                        let mut possible = true;
                        for anchor in folded_buf.split(|c: char| !c.is_alphanumeric()) {
                            if anchor.chars().count() > 2 {
                                match last_seen_token.get(anchor) {
                                    Some(&last_i) if last_i >= min_required_idx => {
                                        if last_i < upper_bound {
                                            upper_bound = last_i;
                                        }
                                    }
                                    _ => {
                                        possible = false;
                                        break;
                                    }
                                }
                            }
                        }
                        possible
                            && (min_required_idx..=upper_bound).rev().any(|later_i| {
                                contains_word_boundary(
                                    &flat_lessons[later_i].corpus_text,
                                    &folded_buf,
                                )
                            })
                    }
                } else {
                    false
                };
                if !reinforced && unsurfaced_set.insert(wid) {
                    unsurfaced.push(wid);
                }
            }
        }
        if !unsurfaced.is_empty() {
            let preview: Vec<&str> = unsurfaced
                .iter()
                .take(5)
                .map(|&id| vocab_map.get(id).copied().unwrap_or(id))
                .collect();
            let suffix = if unsurfaced.len() > 5 {
                format!(" 等 {} 个", unsurfaced.len())
            } else {
                String::new()
            };
            out.push(make_finding(FindingArgs {
                kind: "spiral_gap",
                severity: HealthSeverity::Warning,
                section_id: sid,
                unit_id: uid,
                lesson_id: "",
                title: format!("词汇螺旋缺口：{} 个词引入后未复现", unsurfaced.len()),
                detail: format!(
                    "{}{suffix}。建议在本单元后续练习中追加复现题。",
                    preview.join("、")
                ),
                action_id: "unit.spiral_vocab",
            }));
        }
    }

    // Section-level low_quality check (`course_health.py:293-324`, threshold = 0.70)
    // Skip sections where every lesson is empty (already reported by `empty_lesson`/`section_planned`).
    let has_non_empty_lesson = quality_acc.non_empty_lessons > 0;
    let q_score = quality_acc.finish(true);
    if has_non_empty_lesson && q_score < 0.70 {
        let sname = if section.name.is_empty() {
            sid
        } else {
            &section.name
        };
        out.push(make_finding(FindingArgs {
            kind: "low_quality",
            severity: HealthSeverity::Warning,
            section_id: sid,
            unit_id: "",
            lesson_id: "",
            title: format!("低质章节：{sname}（综合分 {:.2} < 0.70）", q_score),
            detail: "该章节在覆盖率、题型多样性、干扰项、教学法或资源卫生方面偏低，建议进入质量战役定向精修。"
                .to_string(),
            action_id: "quality.campaign_worst_n",
        }));
    }

    if missing_audio_count > 0 {
        let mut f = make_finding(FindingArgs {
            kind: "listening_audio_gap",
            severity: HealthSeverity::Warning,
            section_id: sid,
            unit_id: "",
            lesson_id: "",
            title: format!("听力缺口：{missing_audio_count} 处缺音频资源"),
            detail: "听力阶段或听音/听写/只听题缺少 audioAsset，请补齐路径或生成音频。".to_string(),
            action_id: "listening.fill_gaps",
        });
        f.scope.insert(
            "gaps".to_string(),
            serde_json::to_string(&missing_audio_gaps).unwrap_or_default(),
        );
        out.push(f);
    }
    if missing_transcript_count > 0 {
        let mut f = make_finding(FindingArgs {
            kind: "listening_transcript_gap",
            severity: HealthSeverity::Warning,
            section_id: sid,
            unit_id: "",
            lesson_id: "",
            title: format!("听力文本缺口：{missing_transcript_count} 处缺 transcript"),
            detail: "已有音频但缺少对应原文 transcript，建议补全便于审校与回退。".to_string(),
            action_id: "listening.transcript_gap",
        });
        f.scope.insert(
            "gaps".to_string(),
            serde_json::to_string(&missing_transcript_gaps).unwrap_or_default(),
        );
        out.push(f);
    }
    if empty_phase_count > 0 {
        out.push(make_finding(FindingArgs {
            kind: "listening_empty_phase",
            severity: HealthSeverity::Info,
            section_id: sid,
            unit_id: "",
            lesson_id: "",
            title: format!("听力空阶段：{empty_phase_count} 个阶段没有题目"),
            detail: "可在蓝图编辑器中为该听力阶段补充互动题。".to_string(),
            action_id: "",
        }));
    }

    (has_non_empty_lesson, q_score)
}

fn audit_course_impl(
    bundle: &CourseBundle,
    max_findings: usize,
) -> (Vec<HealthFinding>, usize, Vec<(String, f32)>) {
    let mut findings = Vec::new();
    let mut vocab_map: HashMap<&str, &str> = HashMap::with_capacity(bundle.vocab.len());
    let mut role_map: VocabRoleMap = HashMap::with_capacity(bundle.vocab.len());
    // Maps lowercased term -> Some(first_vocab_translation_trimmed) if first seen in vocab.term,
    // or None if seen only in expressions / fallback `source` field.
    let mut seen_terms: HashMap<String, Option<&str>> =
        HashMap::with_capacity(bundle.vocab.len() + bundle.expressions.len());
    let mut dupe_count = 0usize;
    let mut conflict_count = 0usize;

    for v in &bundle.vocab {
        vocab_map.insert(v.id.as_str(), v.term.as_str());
        let trimmed_term = v.term.trim();
        if !trimmed_term.is_empty() {
            let term_low = trimmed_term.to_lowercase();
            let pos = v.extra.get("pos").and_then(Value::as_str).unwrap_or("");
            let fallback_tag = v.tags.first().map(String::as_str).unwrap_or("");
            let role = if !pos.trim().is_empty() {
                pos.trim().to_lowercase()
            } else {
                fallback_tag.trim().to_lowercase()
            };
            if !role.is_empty() {
                role_map.insert(term_low.clone(), role);
            }
            if let Some(entry) = seen_terms.get_mut(&term_low) {
                dupe_count += 1;
                if entry.is_none() {
                    *entry = Some(v.translation.trim());
                }
            } else {
                seen_terms.insert(term_low, Some(v.translation.trim()));
            }
        } else if let Some(src) = v.extra.get("source").and_then(Value::as_str) {
            let src_trim = src.trim();
            if !src_trim.is_empty() {
                let src_low = src_trim.to_lowercase();
                if let std::collections::hash_map::Entry::Vacant(e) = seen_terms.entry(src_low) {
                    e.insert(None);
                } else {
                    dupe_count += 1;
                }
            }
        }
    }

    for e in &bundle.expressions {
        let trimmed_term = e.term.trim();
        if !trimmed_term.is_empty() {
            let term_low = trimmed_term.to_lowercase();
            if let Some(vocab_tr_opt) = seen_terms.get(&term_low) {
                dupe_count += 1;
                if let Some(vt) = *vocab_tr_opt {
                    let et = e.translation.trim();
                    if !vt.is_empty() && !et.is_empty() && vt != et {
                        conflict_count += 1;
                    }
                }
            } else {
                seen_terms.insert(term_low, None);
            }
        } else if let Some(src) = e.extra.get("source").and_then(Value::as_str) {
            let src_trim = src.trim();
            if !src_trim.is_empty() {
                let src_low = src_trim.to_lowercase();
                if let std::collections::hash_map::Entry::Vacant(e) = seen_terms.entry(src_low) {
                    e.insert(None);
                } else {
                    dupe_count += 1;
                }
            }
        }
    }

    let mut referenced_grammar: HashSet<&str> = HashSet::new();
    let mut lesson_loc: HashMap<&str, (&str, &str, &Lesson)> = HashMap::new();
    let mut completed_sections = 0usize;
    let sec_count = bundle.sections.len();
    let mut section_quality_means: Vec<(String, f32)> = Vec::with_capacity(sec_count);

    if sec_count < 2 {
        let mut local_locs = Vec::new();
        for section in &bundle.sections {
            local_locs.clear();
            let (completed, quality_mean) = audit_section_fused(
                section,
                &role_map,
                &vocab_map,
                &mut referenced_grammar,
                &mut local_locs,
                &mut findings,
            );
            if completed {
                completed_sections += 1;
            }
            section_quality_means.push((section.id.clone(), quality_mean));
            for (lid, sid, uid, lesson) in local_locs.drain(..) {
                lesson_loc.insert(lid, (sid, uid, lesson));
            }
        }
    } else {
        let sections = bundle.sections.as_slice();
        let role_map_ref = &role_map;
        let vocab_map_ref = &vocab_map;
        let next_idx = AtomicUsize::new(0);
        let next_idx_ref = &next_idx;

        let slots = std::thread::scope(|scope| {
            let worker_count = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .clamp(2, 8)
                .min(sec_count);

            let mut handles = Vec::with_capacity(worker_count - 1);
            for _ in 0..(worker_count - 1) {
                handles.push(scope.spawn(move || {
                    let mut local = Vec::new();
                    loop {
                        let i = next_idx_ref.fetch_add(1, Ordering::Relaxed);
                        if i >= sec_count {
                            break;
                        }
                        local.push((
                            i,
                            audit_section_fused_local(&sections[i], role_map_ref, vocab_map_ref),
                        ));
                    }
                    local
                }));
            }

            let mut slots: Vec<Option<SectionAuditOut<'_>>> =
                (0..sec_count).map(|_| None).collect();
            loop {
                let i = next_idx_ref.fetch_add(1, Ordering::Relaxed);
                if i >= sec_count {
                    break;
                }
                slots[i] = Some(audit_section_fused_local(
                    &sections[i],
                    role_map_ref,
                    vocab_map_ref,
                ));
            }
            for h in handles {
                for (i, out) in h.join().expect("section health auditor panicked") {
                    slots[i] = Some(out);
                }
            }
            slots
        });

        for (i, slot) in slots.into_iter().enumerate() {
            let out = slot.expect("every section index audited");
            if out.completed {
                completed_sections += 1;
            }
            section_quality_means.push((sections[i].id.clone(), out.quality_mean));
            referenced_grammar.extend(out.referenced_grammar);
            for (lid, sid, uid, lesson) in out.lesson_loc {
                lesson_loc.insert(lid, (sid, uid, lesson));
            }
            findings.extend(out.findings);
        }
    }

    // Course-level grammar coverage
    let uncovered: Vec<&str> = bundle
        .grammar_points
        .iter()
        .filter(|g| !g.id.is_empty() && !referenced_grammar.contains(g.id.as_str()))
        .map(|g| {
            if g.title.is_empty() {
                g.id.as_str()
            } else {
                g.title.as_str()
            }
        })
        .collect();
    if !uncovered.is_empty() {
        let preview = uncovered
            .iter()
            .take(8)
            .copied()
            .collect::<Vec<_>>()
            .join("、");
        let ellipsis = if uncovered.len() > 8 { "…" } else { "" };
        findings.push(make_finding(FindingArgs {
            kind: "grammar_uncovered",
            severity: HealthSeverity::Info,
            section_id: "",
            unit_id: "",
            lesson_id: "",
            title: format!("语法点未覆盖：{} 个没有任何课时引用", uncovered.len()),
            detail: format!("{preview}{ellipsis}"),
            action_id: "",
        }));
    }

    // Prerequisite sanity (missing / self / cross-section / cycle)
    for (&lid, &(sid, uid, lesson)) in &lesson_loc {
        if lesson.prerequisite_lesson_ids.is_empty() {
            continue;
        }
        let mut bad = BTreeSet::new();
        let mut cross = BTreeSet::new();
        for p in &lesson.prerequisite_lesson_ids {
            if p == lid || !lesson_loc.contains_key(p.as_str()) {
                bad.insert(p.as_str());
            } else if lesson_loc[p.as_str()].0 != sid {
                cross.insert(p.as_str());
            }
        }
        if !bad.is_empty() || !cross.is_empty() {
            let mut parts = Vec::new();
            if !bad.is_empty() {
                parts.push(format!(
                    "指向不存在或自身：{}",
                    bad.into_iter().take(5).collect::<Vec<_>>().join("、")
                ));
            }
            if !cross.is_empty() {
                parts.push(format!(
                    "跨 section：{}",
                    cross.into_iter().take(5).collect::<Vec<_>>().join("、")
                ));
            }
            let lname = if lesson.name.is_empty() {
                lid
            } else {
                &lesson.name
            };
            findings.push(make_finding(FindingArgs {
                kind: "prereq_invalid",
                severity: HealthSeverity::Warning,
                section_id: sid,
                unit_id: uid,
                lesson_id: lid,
                title: format!("前置依赖异常：{lname}"),
                detail: parts.join("；"),
                action_id: "",
            }));
        }
    }

    // Cycle detection on lesson prerequisites (DFS 3-color)
    let mut color: HashMap<&str, u8> = HashMap::new();
    let mut cycle_nodes: BTreeSet<&str> = BTreeSet::new();
    fn dfs<'a>(
        node: &'a str,
        locs: &HashMap<&'a str, (&'a str, &'a str, &'a Lesson)>,
        color: &mut HashMap<&'a str, u8>,
        cycles: &mut BTreeSet<&'a str>,
    ) {
        color.insert(node, 1);
        if let Some(&(_, _, lesson)) = locs.get(node) {
            for p in &lesson.prerequisite_lesson_ids {
                if let Some((&key, _)) = locs.get_key_value(p.as_str()) {
                    match color.get(key).copied().unwrap_or(0) {
                        1 => {
                            cycles.insert(node);
                            cycles.insert(key);
                        }
                        0 => dfs(key, locs, color, cycles),
                        _ => {}
                    }
                }
            }
        }
        color.insert(node, 2);
    }
    for &lid in lesson_loc.keys() {
        if color.get(lid).copied().unwrap_or(0) == 0 {
            dfs(lid, &lesson_loc, &mut color, &mut cycle_nodes);
        }
    }
    for lid in cycle_nodes {
        if let Some(&(sid, uid, lesson)) = lesson_loc.get(lid) {
            let lname = if lesson.name.is_empty() {
                lid
            } else {
                &lesson.name
            };
            findings.push(make_finding(FindingArgs {
                kind: "prereq_cycle",
                severity: HealthSeverity::Error,
                section_id: sid,
                unit_id: uid,
                lesson_id: lid,
                title: format!("前置依赖循环：{lname}"),
                detail: "该课时位于前置依赖环路中，会导致移动端解锁死锁。".to_string(),
                action_id: "",
            }));
        }
    }

    // Resource duplicates & term conflicts
    if dupe_count > 0 {
        findings.push(make_finding(FindingArgs {
            kind: "duplicate_term",
            severity: HealthSeverity::Info,
            section_id: "",
            unit_id: "",
            lesson_id: "",
            title: format!("重复词条：{dupe_count} 条"),
            detail: "跨 vocab / expressions 的重复 term；可在资源库中查重并合并。".to_string(),
            action_id: "resource.dedupe_suggest",
        }));
    }
    if conflict_count > 0 {
        findings.push(make_finding(FindingArgs {
            kind: "term_conflict",
            severity: HealthSeverity::Info,
            section_id: "",
            unit_id: "",
            lesson_id: "",
            title: format!("词条释义冲突：{conflict_count} 对"),
            detail: "同一 term 在 vocab 与 expressions 中释义不同；可在资源库核对统一。"
                .to_string(),
            action_id: "resource.resolve_term_conflicts",
        }));
    }

    findings.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then_with(|| action_rank(&a.action_id).cmp(&action_rank(&b.action_id)))
            .then_with(|| a.section_id.cmp(&b.section_id))
            .then_with(|| a.lesson_id.cmp(&b.lesson_id))
            .then_with(|| a.kind.cmp(&b.kind))
    });

    if max_findings > 0 && findings.len() > max_findings {
        findings.truncate(max_findings);
    }
    (findings, completed_sections, section_quality_means)
}

/// Scan the whole course bundle (read-only) and return ordered findings together with
/// per-section quality means `(section_id, mean)` in exact `bundle.sections` order.
pub fn audit_course_with_quality_means(
    bundle: &CourseBundle,
    max_findings: usize,
) -> (Vec<HealthFinding>, Vec<(String, f32)>) {
    let (findings, _completed_sections, section_quality_means) =
        audit_course_impl(bundle, max_findings);
    (findings, section_quality_means)
}

/// Scan the whole course bundle (read-only) and return findings ordered for triage.
pub fn audit_course(bundle: &CourseBundle, max_findings: usize) -> Vec<HealthFinding> {
    audit_course_with_quality_means(bundle, max_findings).0
}

/// Group dispatchable findings into ordered `RepairStep` items.
pub fn build_repair_plan(findings: &[HealthFinding], limit: usize) -> Vec<RepairStep> {
    let mut grouped: BTreeMap<(String, String), Vec<&HealthFinding>> = BTreeMap::new();
    for f in findings {
        if f.action_id.is_empty() {
            continue;
        }
        let scope_key = if !f.lesson_id.is_empty() {
            format!("lesson:{}", f.lesson_id)
        } else if !f.unit_id.is_empty() {
            format!("unit:{}", f.unit_id)
        } else if !f.section_id.is_empty() {
            format!("section:{}", f.section_id)
        } else {
            "global".to_string()
        };
        grouped
            .entry((f.action_id.clone(), scope_key))
            .or_default()
            .push(f);
    }

    let mut steps: Vec<RepairStep> = grouped
        .into_iter()
        .map(|((action_id, _), mut items)| {
            items.sort_by(|a, b| {
                a.severity
                    .cmp(&b.severity)
                    .then_with(|| a.finding_id.cmp(&b.finding_id))
            });
            let first = items[0];
            let est: usize = items.iter().map(|i| i.estimated_calls).max().unwrap_or(0);
            RepairStep {
                step_id: String::new(),
                action_id,
                title: first.title.clone(),
                section_id: first.section_id.clone(),
                unit_id: first.unit_id.clone(),
                lesson_id: first.lesson_id.clone(),
                finding_ids: items.iter().map(|f| f.finding_id.clone()).collect(),
                scope: first.scope.clone(),
                estimated_calls: est,
                needs_confirm: items.iter().any(|i| i.needs_confirm),
            }
        })
        .collect();

    steps.sort_by(|a, b| {
        action_rank(&a.action_id)
            .cmp(&action_rank(&b.action_id))
            .then_with(|| a.section_id.cmp(&b.section_id))
            .then_with(|| a.lesson_id.cmp(&b.lesson_id))
            .then_with(|| a.action_id.cmp(&b.action_id))
    });
    if limit > 0 && steps.len() > limit {
        steps.truncate(limit);
    }
    for (i, step) in steps.iter_mut().enumerate() {
        step.step_id = format!("step-{:02}", i + 1);
    }
    steps
}
