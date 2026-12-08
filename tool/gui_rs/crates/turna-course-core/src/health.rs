//! Course-level read-only health audit + repair worklist.
//!
//! Mirrors `tool/gui/src/backend/course_health.py`.
//! Never writes to disk and never calls any LLM.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::Value;

use crate::exchange::{detect_duplicates, detect_term_conflicts};
use crate::model::{CourseBundle, Lesson, Section};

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
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "empty_lesson" => "空课",
        "spiral_gap" => "螺旋缺口",
        "reading_empty" => "阅读空段",
        "listening_audio_gap" => "听力缺音频",
        "listening_transcript_gap" => "听力缺文本",
        "listening_empty_phase" => "听力空阶段",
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
        "section.edit" => 60,
        "resource.resolve_term_conflicts" => 70,
        "resource.dedupe_suggest" => 80,
        _ => 90,
    }
}

fn make_finding(
    kind: &str,
    severity: HealthSeverity,
    section_id: &str,
    unit_id: &str,
    lesson_id: &str,
    title: String,
    detail: String,
    action_id: &str,
) -> HealthFinding {
    HealthFinding {
        finding_id: format!("{kind}:{section_id}:{unit_id}:{lesson_id}"),
        kind: kind.to_string(),
        kind_label: kind_label(kind).to_string(),
        severity,
        title,
        detail,
        section_id: section_id.to_string(),
        unit_id: unit_id.to_string(),
        lesson_id: lesson_id.to_string(),
        action_id: action_id.to_string(),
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

fn audit_section(section: &Section, vocab_map: &HashMap<&str, &str>) -> Vec<HealthFinding> {
    let mut out = Vec::new();
    let sid = section.id.as_str();
    if sid.is_empty() {
        return out;
    }

    if section.units.is_empty() {
        out.push(make_finding(
            "section_planned",
            HealthSeverity::Info,
            sid,
            "",
            "",
            format!("待施工章节：{}", if section.name.is_empty() { sid } else { &section.name }),
            "该章节尚无单元或课时；属于课程完成度提示，不是技术校验错误。".to_string(),
            "",
        ));
        return out;
    }

    // Track introduced vs reinforced wordIds for spiral gap check.
    let mut introduced_words: BTreeSet<String> = BTreeSet::new();
    let mut practiced_words: HashSet<String> = HashSet::new();

    let mut missing_audio_count = 0usize;
    let mut missing_transcript_count = 0usize;
    let mut empty_phase_count = 0usize;

    for unit in &section.units {
        let uid = unit.id.as_str();
        for lesson in &unit.lessons {
            let lid = lesson.id.as_str();
            let lname = if lesson.name.is_empty() { lid } else { &lesson.name };
            if lid.is_empty() {
                continue;
            }

            if lesson.is_empty() {
                out.push(make_finding(
                    "empty_lesson",
                    HealthSeverity::Warning,
                    sid,
                    uid,
                    lid,
                    format!("空课：{lname}"),
                    "该课没有任何题目或页面内容。可在编辑器中套用预设或手动添加题项。".to_string(),
                    "lesson.fill_empty",
                ));
                continue;
            }

            // Reading empty passage check
            if lesson.template.as_deref() == Some("reading") {
                let paragraphs = lesson
                    .content
                    .get("readingPassage")
                    .and_then(|p| p.get("paragraphs"))
                    .and_then(|v| v.as_array());
                let non_empty_para = paragraphs
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str())
                            .any(|s| !s.trim().is_empty())
                    })
                    .unwrap_or(false);
                if !non_empty_para {
                    out.push(make_finding(
                        "reading_empty",
                        HealthSeverity::Warning,
                        sid,
                        uid,
                        lid,
                        format!("阅读空段：{lname}"),
                        "阅读课缺少非空段落（readingPassage.paragraphs）。".to_string(),
                        "reading.passages_gen",
                    ));
                }
            }

            // Listening phase checks
            if let Some(phases) = lesson
                .content
                .get("listeningPhases")
                .and_then(|v| v.as_array())
            {
                for phase in phases {
                    let ptype = phase.get("type").and_then(|v| v.as_str()).unwrap_or("");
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
                        } else if !has_transcript {
                            missing_transcript_count += 1;
                        }
                    }
                    if ptype != "summary" && items.map(|a| a.is_empty()).unwrap_or(true) {
                        empty_phase_count += 1;
                    }
                }
            }

            // Per-interaction checks (readAloud empty target, listenAndPick audio, spiral tracking)
            for item in iter_lesson_interactions(lesson) {
                let rt = item.get("runtimeType").and_then(|v| v.as_str()).unwrap_or("");
                if rt == "readAloud" {
                    let target = item
                        .get("targetText")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    if target.is_empty() {
                        let iid = item.get("id").and_then(|v| v.as_str()).unwrap_or("未编号");
                        out.push(make_finding(
                            "read_aloud_empty_target",
                            HealthSeverity::Warning,
                            sid,
                            uid,
                            lid,
                            format!("跟读缺目标句：{lname}（题 {iid}）"),
                            "跟读练习缺少 targetText，移动端将无法朗读与打分比对。".to_string(),
                            "",
                        ));
                    }
                }
                if rt == "listenAndPick" {
                    let audio = item
                        .get("audioAsset")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    if audio.is_empty() {
                        missing_audio_count += 1;
                    }
                }
                if let Some(wid) = item.get("wordId").and_then(|v| v.as_str()) {
                    if !wid.is_empty() {
                        if rt == "showWord" {
                            introduced_words.insert(wid.to_string());
                        } else {
                            practiced_words.insert(wid.to_string());
                        }
                    }
                }
            }
        }
    }

    // Spiral gap: introduced via showWord in this section, never practiced in any other item
    let unsurfaced: Vec<String> = introduced_words
        .into_iter()
        .filter(|w| !practiced_words.contains(w))
        .collect();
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
        out.push(make_finding(
            "spiral_gap",
            HealthSeverity::Warning,
            sid,
            "",
            "",
            format!("词汇螺旋缺口：{} 个词引入后未复现", unsurfaced.len()),
            format!("{}{suffix}。建议在本节后续练习中追加复现题。", preview.join("、")),
            "unit.spiral_vocab",
        ));
    }

    if missing_audio_count > 0 {
        out.push(make_finding(
            "listening_audio_gap",
            HealthSeverity::Warning,
            sid,
            "",
            "",
            format!("听力缺口：{missing_audio_count} 处缺音频资源"),
            "听力阶段或听音选词缺少 audioAsset，请补齐路径或生成音频。".to_string(),
            "listening.fill_gaps",
        ));
    }
    if missing_transcript_count > 0 {
        out.push(make_finding(
            "listening_transcript_gap",
            HealthSeverity::Warning,
            sid,
            "",
            "",
            format!("听力文本缺口：{missing_transcript_count} 处缺 transcript"),
            "已有音频但缺少对应原文 transcript，建议补全便于审校与回退。".to_string(),
            "listening.transcript_gap",
        ));
    }
    if empty_phase_count > 0 {
        out.push(make_finding(
            "listening_empty_phase",
            HealthSeverity::Info,
            sid,
            "",
            "",
            format!("听力空阶段：{empty_phase_count} 个阶段没有题目"),
            "可在蓝图编辑器中为该听力阶段补充互动题。".to_string(),
            "",
        ));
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
        findings.extend(audit_section(section, &vocab_map));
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
        let preview = uncovered.iter().take(8).copied().collect::<Vec<_>>().join("、");
        let ellipsis = if uncovered.len() > 8 { "…" } else { "" };
        findings.push(make_finding(
            "grammar_uncovered",
            HealthSeverity::Info,
            "",
            "",
            "",
            format!("语法点未覆盖：{} 个没有任何课时引用", uncovered.len()),
            format!("{preview}{ellipsis}"),
            "",
        ));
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
            let lname = if lesson.name.is_empty() { lid } else { &lesson.name };
            findings.push(make_finding(
                "prereq_invalid",
                HealthSeverity::Warning,
                sid,
                uid,
                lid,
                format!("前置依赖异常：{lname}"),
                parts.join("；"),
                "",
            ));
        }
    }

    // Cycle detection on lesson prerequisites (DFS 3-color)
    let mut color: HashMap<&str, u8> = HashMap::new(); // 0=white, 1=gray, 2=black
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
            let lname = if lesson.name.is_empty() { lid } else { &lesson.name };
            findings.push(make_finding(
                "prereq_cycle",
                HealthSeverity::Error,
                sid,
                uid,
                lid,
                format!("前置依赖循环：{lname}"),
                "该课时位于前置依赖环路中，会导致移动端解锁死锁。".to_string(),
                "",
            ));
        }
    }

    // Resource duplicates & term conflicts
    let dupes = detect_duplicates(bundle);
    if !dupes.is_empty() {
        findings.push(make_finding(
            "duplicate_term",
            HealthSeverity::Info,
            "",
            "",
            "",
            format!("重复词条：{} 条", dupes.len()),
            "跨 vocab / expressions 的重复 term；可在资源库中查重并合并。".to_string(),
            "resource.dedupe_suggest",
        ));
    }
    let conflicts = detect_term_conflicts(bundle);
    if !conflicts.is_empty() {
        findings.push(make_finding(
            "term_conflict",
            HealthSeverity::Info,
            "",
            "",
            "",
            format!("词条释义冲突：{} 对", conflicts.len()),
            "同一 term 在 vocab 与 expressions 中释义不同；可在资源库核对统一。".to_string(),
            "resource.resolve_term_conflicts",
        ));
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
            items.sort_by(|a, b| a.severity.cmp(&b.severity).then_with(|| a.finding_id.cmp(&b.finding_id)));
            let first = items[0];
            RepairStep {
                step_id: String::new(),
                action_id,
                title: first.title.clone(),
                section_id: first.section_id.clone(),
                unit_id: first.unit_id.clone(),
                lesson_id: first.lesson_id.clone(),
                finding_ids: items.iter().map(|f| f.finding_id.clone()).collect(),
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
