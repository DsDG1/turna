//! Course-level read-only health audit + repair worklist + section quality scoring.
//!
//! Mirrors `tool/gui/src/backend/course_health.py` & `content_quality.py` spiral/reading/quality checks.
//! Never writes to disk and never calls any LLM.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::Value;

use crate::exchange::{detect_duplicates, detect_term_conflicts};
use crate::grading::fold_turkish;
use crate::model::{CourseBundle, Lesson, Section, VocabEntry};
use crate::pedagogy::evaluate_lesson_pedagogy;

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
    let findings = audit_course(bundle, max_findings);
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
    let completed_sections = bundle
        .sections
        .iter()
        .filter(|s| !s.units.is_empty() && s.units.iter().any(|u| u.lessons.iter().any(|l| !l.is_empty())))
        .count();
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

/// Collect every interaction JSON object in a lesson across all container shapes.
pub fn iter_lesson_interactions(lesson: &Lesson) -> Vec<&Value> {
    let mut out = Vec::new();
    let obj = &lesson.content;
    for key in ["subLessons", "stages", "listeningPhases"] {
        if let Some(arr) = obj.get(key).and_then(|v| v.as_array()) {
            for container in arr {
                if let Some(items) = container.get("items").and_then(|v| v.as_array()) {
                    out.extend(items.iter());
                }
                if let Some(stages) = container.get("stages").and_then(|v| v.as_array()) {
                    for st in stages {
                        if let Some(items) = st.get("items").and_then(|v| v.as_array()) {
                            out.extend(items.iter());
                        }
                    }
                }
            }
        }
    }
    if let Some(items) = obj.get("items").and_then(|v| v.as_array()) {
        out.extend(items.iter());
    }
    if let Some(items) = obj.get("questions").and_then(|v| v.as_array()) {
        out.extend(items.iter());
    }
    out
}

fn collect_lesson_grammar_refs(lesson: &Lesson, out: &mut HashSet<String>) {
    if let Some(arr) = lesson
        .content
        .get("linkedGrammarPointIds")
        .and_then(|v| v.as_array())
    {
        for id in arr.iter().filter_map(|v| v.as_str()) {
            if !id.is_empty() {
                out.insert(id.to_string());
            }
        }
    }
    for item in iter_lesson_interactions(lesson) {
        if let Some(gid) = item.get("grammarPointId").and_then(|v| v.as_str()) {
            if !gid.is_empty() {
                out.insert(gid.to_string());
            }
        }
    }
}

fn is_placeholder_text(s: &str) -> bool {
    let low = s.trim().to_lowercase();
    low.is_empty()
        || matches!(low.as_str(), "..." | "…" | "tbd" | "todo" | "[待补]" | "待补")
        || low.contains("[待补]")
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

/// Extract searchable folded text corpus from a lesson (reading passage + all non-showWord items)
/// to accurately detect vocabulary spiral reinforcement (mirrors `content_quality.py:evaluate_unit_spiral`).
fn collect_lesson_practice_corpus(lesson: &Lesson) -> (HashSet<String>, String) {
    let mut explicit_ids = HashSet::new();
    let mut text_buf = String::new();

    if let Some(rp) = lesson.content.get("readingPassage").and_then(Value::as_object) {
        if let Some(wfm) = rp.get("wordFormMap").and_then(Value::as_object) {
            for target in wfm.values().filter_map(Value::as_str) {
                explicit_ids.insert(target.to_string());
            }
        }
        if let Some(linked) = rp.get("linkedWordIds").and_then(Value::as_array) {
            for wid in linked.iter().filter_map(Value::as_str) {
                explicit_ids.insert(wid.to_string());
            }
        }
        if let Some(paras) = rp.get("paragraphs").and_then(Value::as_array) {
            for p in paras.iter().filter_map(Value::as_str) {
                text_buf.push(' ');
                text_buf.push_str(&fold_turkish(p));
            }
        }
    }

    for item in iter_lesson_interactions(lesson) {
        let rt = item.get("runtimeType").and_then(Value::as_str).unwrap_or("");
        if rt == "showWord" {
            continue;
        }
        if let Some(wid) = item.get("wordId").and_then(Value::as_str) {
            if !wid.is_empty() {
                explicit_ids.insert(wid.to_string());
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
                text_buf.push_str(&fold_turkish(s));
            }
        }
        for key in ["options", "choices", "scrambled", "correct", "acceptedAnswers"] {
            if let Some(arr) = item.get(key).and_then(Value::as_array) {
                for s in arr.iter().filter_map(Value::as_str) {
                    text_buf.push(' ');
                    text_buf.push_str(&fold_turkish(s));
                }
            }
        }
    }

    (explicit_ids, text_buf)
}

/// Fast, deterministic section quality score in `0.0..=1.0` used by `health.rs` and `stats.rs`.
pub fn compute_section_quality_mean(section: &Section, vocab: &[VocabEntry]) -> f32 {
    if section.units.is_empty() {
        return 1.0;
    }
    let mut total_lessons = 0usize;
    let mut non_empty_lessons = 0usize;
    let mut total_items = 0usize;
    let mut rts = HashSet::new();
    let mut mcq_total = 0usize;
    let mut mcq_good = 0usize;
    let mut audio_needed = 0usize;
    let mut audio_ok = 0usize;
    let mut hygiene_issues = 0usize;
    let mut pedagogy_warnings = 0usize;
    let mut has_guide_pages = false;

    let level = section.level.as_deref().unwrap_or("A1");

    for u in &section.units {
        for l in &u.lessons {
            total_lessons += 1;
            if !l.is_empty() {
                non_empty_lessons += 1;
            }
            if let Some(pages) = l.content.get("pages").and_then(Value::as_array) {
                if !pages.is_empty() {
                    has_guide_pages = true;
                }
                if let Ok(s) = serde_json::to_string(pages) {
                    if s.contains("[待补]") {
                        hygiene_issues += 1;
                    }
                }
            }
            pedagogy_warnings += evaluate_lesson_pedagogy(l, level, vocab).len();
            if let Some(phases) = l.content.get("listeningPhases").and_then(Value::as_array) {
                for ph in phases {
                    let pt = ph.get("type").and_then(Value::as_str).unwrap_or("");
                    if matches!(pt, "dialogue" | "summary") {
                        audio_needed += 1;
                        let has_a = ph
                            .get("audioAsset")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.trim().is_empty());
                        let has_t = ph
                            .get("transcript")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.trim().is_empty());
                        if has_a && has_t {
                            audio_ok += 1;
                        }
                    }
                }
            }
            for item in iter_lesson_interactions(l) {
                total_items += 1;
                let rt = item.get("runtimeType").and_then(Value::as_str).unwrap_or("");
                if !rt.is_empty() {
                    rts.insert(rt.to_string());
                } else {
                    hygiene_issues += 1;
                }
                if matches!(rt, "multipleChoice" | "listenAndPick" | "readingMcq") {
                    mcq_total += 1;
                    if let Some(opts) = item.get("options").and_then(Value::as_array) {
                        let uniq: HashSet<String> = opts
                            .iter()
                            .filter_map(Value::as_str)
                            .map(|s| s.trim().to_lowercase())
                            .filter(|s| !s.is_empty())
                            .collect();
                        if opts.len() >= 3 && uniq.len() == opts.len() {
                            mcq_good += 1;
                        }
                    }
                }
                if matches!(rt, "listenAndPick" | "typeTheWord") {
                    audio_needed += 1;
                    if item
                        .get("audioAsset")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.trim().is_empty())
                    {
                        audio_ok += 1;
                    }
                }
                if let Ok(s) = serde_json::to_string(item) {
                    if s.contains("[待补]") {
                        hygiene_issues += 1;
                    }
                }
            }
        }
    }

    if total_lessons == 0 {
        return 1.0;
    }
    let coverage = non_empty_lessons as f32 / total_lessons as f32;
    let diversity = (rts.len() as f32 / 4.0).min(1.0);
    let distractors = if mcq_total == 0 {
        1.0
    } else {
        mcq_good as f32 / mcq_total as f32
    };
    let audio_ready = if audio_needed == 0 {
        1.0
    } else {
        audio_ok as f32 / audio_needed as f32
    };
    let hygiene = if total_items == 0 {
        if has_guide_pages && hygiene_issues == 0 {
            1.0
        } else if has_guide_pages {
            (1.0 - hygiene_issues as f32 * 0.25).max(0.0)
        } else {
            0.0
        }
    } else {
        (1.0 - (hygiene_issues as f32 / total_items as f32)).max(0.0)
    };
    let ped_score = (1.0 - (pedagogy_warnings as f32 / (total_lessons * 3).max(1) as f32)).max(0.0);

    ((coverage + diversity + distractors + audio_ready + hygiene + ped_score) / 6.0).clamp(0.0, 1.0)
}

fn audit_section(
    section: &Section,
    vocab: &[VocabEntry],
    vocab_map: &HashMap<&str, &str>,
) -> Vec<HealthFinding> {
    let mut out = Vec::new();
    let sid = section.id.as_str();
    if sid.is_empty() {
        return out;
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
        return out;
    }

    let mut missing_audio_count = 0usize;
    let mut missing_transcript_count = 0usize;
    let mut missing_audio_gaps: Vec<String> = Vec::new();
    let mut missing_transcript_gaps: Vec<String> = Vec::new();
    let mut empty_phase_count = 0usize;

    // Precompute flat ordered lesson metadata across ALL units in this section
    // for section-wide spiral reinforcement checks.
    struct FlatLessonSpiral {
        unit_idx: usize,
        intro_words: BTreeSet<String>,
        corpus: (HashSet<String>, String),
    }
    let mut flat_lessons: Vec<FlatLessonSpiral> = Vec::new();
    for (u_idx, unit) in section.units.iter().enumerate() {
        for lesson in &unit.lessons {
            let mut intro_in_this_lesson = BTreeSet::new();
            for item in iter_lesson_interactions(lesson) {
                if item.get("runtimeType").and_then(Value::as_str) == Some("showWord") {
                    if let Some(wid) = item.get("wordId").and_then(Value::as_str) {
                        if !wid.is_empty() {
                            intro_in_this_lesson.insert(wid.to_string());
                        }
                    }
                }
            }
            flat_lessons.push(FlatLessonSpiral {
                unit_idx: u_idx,
                intro_words: intro_in_this_lesson,
                corpus: collect_lesson_practice_corpus(lesson),
            });
        }
    }

    let mut global_cursor = 0usize;
    for (u_idx, unit) in section.units.iter().enumerate() {
        let uid = unit.id.as_str();
        let unit_start = global_cursor;
        let unit_end = unit_start + unit.lessons.len();
        global_cursor = unit_end;

        for lesson in &unit.lessons {
            let lid = lesson.id.as_str();
            let lname = if lesson.name.is_empty() {
                lid
            } else {
                &lesson.name
            };

            if lid.is_empty() {
                continue;
            }

            // Reading empty / placeholder passage check (runs BEFORE empty_lesson continue!)
            if lesson.template.as_deref() == Some("reading") {
                let rp = lesson.content.get("readingPassage").and_then(Value::as_object);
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
                        detail: "阅读课缺少非占位标题或正文段落（readingPassage.title / paragraphs）。"
                            .to_string(),
                        action_id: "reading.passages_gen",
                    }));
                }
            }

            if lesson.is_empty() {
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
                continue;
            }

            // Listening phase checks
            if let Some(phases) = lesson
                .content
                .get("listeningPhases")
                .and_then(|v| v.as_array())
            {
                for phase in phases {
                    let ptype = phase.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    let pid = phase.get("id").and_then(|v| v.as_str()).unwrap_or(ptype);
                    let items = phase.get("items").and_then(|v| v.as_array());
                    let has_audio = phase
                        .get("audioAsset")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| !s.trim().is_empty());
                    let has_transcript = phase
                        .get("transcript")
                        .and_then(|v| v.as_str())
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

            // Per-interaction checks (readAloud, listenAndPick, typeTheWord, listenOnly)
            for item in iter_lesson_interactions(lesson) {
                let rt = item.get("runtimeType").and_then(|v| v.as_str()).unwrap_or("");
                let iid = item.get("id").and_then(|v| v.as_str()).unwrap_or("未编号");
                match rt {
                    "readAloud" => {
                        let target = item
                            .get("targetText")
                            .and_then(|v| v.as_str())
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
                            .and_then(|v| v.as_str())
                            .is_some_and(|s| !s.trim().is_empty());
                        let has_t = item
                            .get("transcript")
                            .and_then(|v| v.as_str())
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
        }

        // Section-wide spiral reinforcement check with word-boundary matching (len > 2).
        let mut unsurfaced: Vec<String> = Vec::new();
        for g_idx in unit_start..unit_end {
            let intro_set = &flat_lessons[g_idx].intro_words;
            if intro_set.is_empty() {
                continue;
            }
            let check_range = if g_idx + 1 < flat_lessons.len() {
                (g_idx + 1)..flat_lessons.len()
            } else {
                g_idx..(g_idx + 1)
            };
            let _ = flat_lessons[g_idx].unit_idx == u_idx;
            for wid in intro_set {
                let folded_term = vocab_map
                    .get(wid.as_str())
                    .map(|t| fold_turkish(t.trim()))
                    .unwrap_or_default();
                let reinforced = check_range.clone().any(|later_i| {
                    let (ref ids, ref corpus) = flat_lessons[later_i].corpus;
                    ids.contains(wid)
                        || (!folded_term.is_empty() && contains_word_boundary(corpus, &folded_term))
                });
                if !reinforced && !unsurfaced.contains(wid) {
                    unsurfaced.push(wid.clone());
                }
            }
        }
        if !unsurfaced.is_empty() {
            let preview: Vec<String> = unsurfaced
                .iter()
                .take(5)
                .map(|id| {
                    vocab_map
                        .get(id.as_str())
                        .map(|t| (*t).to_string())
                        .unwrap_or_else(|| id.clone())
                })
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
    let has_non_empty_lesson = section
        .units
        .iter()
        .any(|u| u.lessons.iter().any(|l| !l.is_empty()));
    let q_score = compute_section_quality_mean(section, vocab);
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
            detail: "听力阶段或听音/听写/只听题缺少 audioAsset，请补齐路径或生成音频。"
                .to_string(),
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

    out
}

/// Scan the whole course bundle (read-only) and return findings ordered for triage.
pub fn audit_course(bundle: &CourseBundle, max_findings: usize) -> Vec<HealthFinding> {
    let mut findings = Vec::new();
    let vocab_map: HashMap<&str, &str> = bundle
        .vocab
        .iter()
        .map(|v| (v.id.as_str(), v.term.as_str()))
        .collect();

    for section in &bundle.sections {
        findings.extend(audit_section(section, &bundle.vocab, &vocab_map));
    }

    // Course-level grammar coverage
    let mut referenced_grammar = HashSet::new();
    for section in &bundle.sections {
        for unit in &section.units {
            for lesson in &unit.lessons {
                collect_lesson_grammar_refs(lesson, &mut referenced_grammar);
            }
        }
    }
    let uncovered: Vec<&str> = bundle
        .grammar_points
        .iter()
        .filter(|g| !g.id.is_empty() && !referenced_grammar.contains(&g.id))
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
    let mut lesson_loc: HashMap<&str, (&str, &str, &Lesson)> = HashMap::new();
    for section in &bundle.sections {
        for unit in &section.units {
            for lesson in &unit.lessons {
                if !lesson.id.is_empty() {
                    lesson_loc.insert(lesson.id.as_str(), (&section.id, &unit.id, lesson));
                }
            }
        }
    }

    for (&lid, &(sid, uid, lesson)) in &lesson_loc {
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
    let dupes = detect_duplicates(bundle);
    if !dupes.is_empty() {
        findings.push(make_finding(FindingArgs {
            kind: "duplicate_term",
            severity: HealthSeverity::Info,
            section_id: "",
            unit_id: "",
            lesson_id: "",
            title: format!("重复词条：{} 条", dupes.len()),
            detail: "跨 vocab / expressions 的重复 term；可在资源库中查重并合并。".to_string(),
            action_id: "resource.dedupe_suggest",
        }));
    }
    let conflicts = detect_term_conflicts(bundle);
    if !conflicts.is_empty() {
        findings.push(make_finding(FindingArgs {
            kind: "term_conflict",
            severity: HealthSeverity::Info,
            section_id: "",
            unit_id: "",
            lesson_id: "",
            title: format!("词条释义冲突：{} 对", conflicts.len()),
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
    findings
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
