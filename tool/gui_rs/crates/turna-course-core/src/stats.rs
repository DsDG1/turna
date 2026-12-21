//! Pure-Rust overview statistics and hierarchical Markdown export.
//!
//! Mirrors the retired Python editor.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Map, Value};

use crate::health::SectionQualityAcc;
use crate::model::{CourseBundle, Lesson, Section};
use crate::pedagogy::{build_vocab_role_map, VocabRoleMap};
use crate::schema::{InteractionType, TemplateType};
use crate::validator::{Problem, ProblemLevel};

#[inline]
fn inc_str_count(map: &mut BTreeMap<String, usize>, key: &str) {
    if let Some(v) = map.get_mut(key) {
        *v += 1;
    } else {
        map.insert(key.to_string(), 1);
    }
}

/// Template-aware emptiness check given a precomputed `item_count`, matching `Lesson::is_empty`.
fn lesson_is_empty_given_count(lesson: &Lesson, item_count: usize, tpl: TemplateType) -> bool {
    if item_count > 0 {
        return false;
    }
    match tpl {
        TemplateType::Reading => {
            if let Some(rp) = lesson
                .content
                .get("readingPassage")
                .and_then(Value::as_object)
            {
                let has_paras = rp
                    .get("paragraphs")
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
            if let Some(phases) = lesson
                .content
                .get("listeningPhases")
                .and_then(Value::as_array)
            {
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
            if let Some(turns) = lesson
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

#[inline]
fn feed_lesson_item_local<'a>(
    item: &'a Value,
    sec_counts: &mut BTreeMap<String, usize>,
    quality_acc: &mut SectionQualityAcc<'a>,
) {
    if let Some(rt) = item.get("runtimeType").and_then(Value::as_str) {
        inc_str_count(sec_counts, rt);
    }
    quality_acc.feed_interaction(item);
}

struct UsedRefCollector<'s, 'b> {
    vocab_ids: &'s HashSet<&'b str>,
    expr_ids: &'s HashSet<&'b str>,
    grammar_ids: &'s HashSet<&'b str>,
    used_vocab: HashSet<&'b str>,
    used_expr: HashSet<&'b str>,
    used_grammar: HashSet<&'b str>,
}

impl<'b> UsedRefCollector<'_, 'b> {
    fn visit_map(&mut self, map: &'b Map<String, Value>) {
        let is_anki_html = map.get("runtimeType").and_then(Value::as_str) == Some("ankiHtmlCard");
        if !is_anki_html {
            if let Some(id) = map.get("wordId").and_then(Value::as_str) {
                if !id.is_empty() && self.vocab_ids.contains(id) {
                    self.used_vocab.insert(id);
                }
            }
        }
        if let Some(wfm) = map.get("wordFormMap").and_then(Value::as_object) {
            for target in wfm.values() {
                if let Some(id) = target.as_str() {
                    if !id.is_empty() && self.vocab_ids.contains(id) {
                        self.used_vocab.insert(id);
                    }
                }
            }
        }
        if let Some(id) = map.get("expressionId").and_then(Value::as_str) {
            if !id.is_empty() && self.expr_ids.contains(id) {
                self.used_expr.insert(id);
            }
        }
        if let Some(id) = map.get("grammarPointId").and_then(Value::as_str) {
            if !id.is_empty() && self.grammar_ids.contains(id) {
                self.used_grammar.insert(id);
            }
        }
        for key in ["linkedWordIds", "targetWordIds"] {
            if let Some(arr) = map.get(key).and_then(Value::as_array) {
                for v in arr {
                    if let Some(id) = v.as_str() {
                        if !id.is_empty() && self.vocab_ids.contains(id) {
                            self.used_vocab.insert(id);
                        }
                    }
                }
            }
        }
        for key in ["linkedExpressionIds", "targetExpressionIds"] {
            if let Some(arr) = map.get(key).and_then(Value::as_array) {
                for v in arr {
                    if let Some(id) = v.as_str() {
                        if !id.is_empty() && self.expr_ids.contains(id) {
                            self.used_expr.insert(id);
                        }
                    }
                }
            }
        }
        for key in ["linkedGrammarPointIds", "targetGrammarPointIds"] {
            if let Some(arr) = map.get(key).and_then(Value::as_array) {
                for v in arr {
                    if let Some(id) = v.as_str() {
                        if !id.is_empty() && self.grammar_ids.contains(id) {
                            self.used_grammar.insert(id);
                        }
                    }
                }
            }
        }
        for child in map.values() {
            self.visit_value(child);
        }
    }

    fn visit_value(&mut self, val: &'b Value) {
        match val {
            Value::Object(map) => self.visit_map(map),
            Value::Array(arr) => {
                for child in arr {
                    self.visit_value(child);
                }
            }
            _ => {}
        }
    }

    fn visit_lesson(&mut self, lesson: &'b Lesson) {
        self.visit_map(&lesson.content);
        for val in lesson.extra.values() {
            self.visit_value(val);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SectionSummary {
    pub id: String,
    pub name: String,
    pub level: String,
    pub unit_count: usize,
    pub lesson_count: usize,
    pub empty_lesson_count: usize,
    pub item_count: usize,
    pub quality_mean: f32,
    pub quality_badge: String, // "ok" | "warning" | "error"
    pub template_counts: BTreeMap<String, usize>,
    pub interaction_counts: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Default)]
pub struct OverviewStats {
    pub section_count: usize,
    pub unit_count: usize,
    pub lesson_count: usize,
    pub empty_lesson_count: usize,
    pub total_items: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub vocab_total: usize,
    pub vocab_referenced: usize,
    pub expression_total: usize,
    pub expression_referenced: usize,
    pub grammar_total: usize,
    pub grammar_referenced: usize,
    pub template_counts: BTreeMap<String, usize>,
    pub interaction_counts: BTreeMap<String, usize>,
    pub sections: Vec<SectionSummary>,
}

struct SectionStatsOut<'b> {
    summary: SectionSummary,
    used_vocab: HashSet<&'b str>,
    used_expr: HashSet<&'b str>,
    used_grammar: HashSet<&'b str>,
}

fn compute_section_stats<'b>(
    section: &'b Section,
    shell_levels: &HashMap<&str, &str>,
    vocab_ids: &HashSet<&'b str>,
    expr_ids: &HashSet<&'b str>,
    grammar_ids: &HashSet<&'b str>,
    role_map: &VocabRoleMap,
) -> SectionStatsOut<'b> {
    let level = section
        .level
        .as_deref()
        .or_else(|| shell_levels.get(section.id.as_str()).copied())
        .unwrap_or_default()
        .to_string();
    let quality_level = section.level.as_deref().unwrap_or("A1");

    let mut sec_summary = SectionSummary {
        id: section.id.clone(),
        name: section.name.clone(),
        level,
        unit_count: section.units.len(),
        ..Default::default()
    };
    let mut quality_acc = SectionQualityAcc::default();
    let mut ref_collector = UsedRefCollector {
        vocab_ids,
        expr_ids,
        grammar_ids,
        used_vocab: HashSet::new(),
        used_expr: HashSet::new(),
        used_grammar: HashSet::new(),
    };

    for unit in &section.units {
        sec_summary.lesson_count += unit.lessons.len();

        for lesson in &unit.lessons {
            let tpl_type = lesson.template_type();
            let tpl = tpl_type.as_str();
            inc_str_count(&mut sec_summary.template_counts, tpl);

            let mut lesson_items = 0usize;
            if let Some(pages) = lesson.content.get("pages").and_then(Value::as_array) {
                lesson_items += pages.len();
            }

            for container_key in ["subLessons", "stages", "listeningPhases"] {
                if let Some(containers) =
                    lesson.content.get(container_key).and_then(Value::as_array)
                {
                    for container in containers {
                        if let Some(items) = container.get("items").and_then(Value::as_array) {
                            lesson_items += items.len();
                            for item in items {
                                feed_lesson_item_local(
                                    item,
                                    &mut sec_summary.interaction_counts,
                                    &mut quality_acc,
                                );
                            }
                        }
                        if let Some(stages) = container.get("stages").and_then(Value::as_array) {
                            for st in stages {
                                if let Some(items) = st.get("items").and_then(Value::as_array) {
                                    lesson_items += items.len();
                                    for item in items {
                                        feed_lesson_item_local(
                                            item,
                                            &mut sec_summary.interaction_counts,
                                            &mut quality_acc,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(items) = lesson.content.get("items").and_then(Value::as_array) {
                for item in items {
                    feed_lesson_item_local(
                        item,
                        &mut sec_summary.interaction_counts,
                        &mut quality_acc,
                    );
                }
            }
            if let Some(questions) = lesson.content.get("questions").and_then(Value::as_array) {
                lesson_items += questions.len();
                for item in questions {
                    feed_lesson_item_local(
                        item,
                        &mut sec_summary.interaction_counts,
                        &mut quality_acc,
                    );
                }
            }

            sec_summary.item_count += lesson_items;

            let lesson_empty = lesson_is_empty_given_count(lesson, lesson_items, tpl_type);
            if lesson_empty {
                sec_summary.empty_lesson_count += 1;
            }
            quality_acc.feed_lesson_meta(lesson, lesson_empty, quality_level, role_map);

            ref_collector.visit_lesson(lesson);
        }
    }

    let quality_mean = quality_acc.finish(!section.units.is_empty());
    sec_summary.quality_mean = quality_mean;
    sec_summary.quality_badge = if quality_mean >= 0.80 {
        "ok"
    } else if quality_mean >= 0.65 {
        "warning"
    } else {
        "error"
    }
    .to_string();

    SectionStatsOut {
        summary: sec_summary,
        used_vocab: ref_collector.used_vocab,
        used_expr: ref_collector.used_expr,
        used_grammar: ref_collector.used_grammar,
    }
}

impl OverviewStats {
    pub fn compute(bundle: &CourseBundle, problems: &[Problem]) -> Self {
        let mut stats = OverviewStats {
            section_count: bundle.sections.len(),
            vocab_total: bundle.vocab.len(),
            expression_total: bundle.expressions.len(),
            grammar_total: bundle.grammar_points.len(),
            sections: Vec::with_capacity(bundle.sections.len()),
            ..Default::default()
        };

        for p in problems {
            match p.level {
                ProblemLevel::Error => stats.error_count += 1,
                ProblemLevel::Warning => stats.warning_count += 1,
            }
        }

        let vocab_ids: HashSet<&str> = bundle.vocab.iter().map(|v| v.id.as_str()).collect();
        let expr_ids: HashSet<&str> = bundle.expressions.iter().map(|e| e.id.as_str()).collect();
        let grammar_ids: HashSet<&str> = bundle
            .grammar_points
            .iter()
            .map(|g| g.id.as_str())
            .collect();
        let shell_levels: HashMap<&str, &str> = bundle
            .index
            .sections
            .iter()
            .filter_map(|s| s.level.as_deref().map(|l| (s.id.as_str(), l)))
            .collect();
        let role_map = build_vocab_role_map(&bundle.vocab);

        let sec_count = bundle.sections.len();
        let section_outputs: Vec<SectionStatsOut<'_>> = if sec_count < 2 {
            bundle
                .sections
                .iter()
                .map(|sec| {
                    compute_section_stats(
                        sec,
                        &shell_levels,
                        &vocab_ids,
                        &expr_ids,
                        &grammar_ids,
                        &role_map,
                    )
                })
                .collect()
        } else {
            let sections = bundle.sections.as_slice();
            let shell_levels_ref = &shell_levels;
            let vocab_ids_ref = &vocab_ids;
            let expr_ids_ref = &expr_ids;
            let grammar_ids_ref = &grammar_ids;
            let role_map_ref = &role_map;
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
                                compute_section_stats(
                                    &sections[i],
                                    shell_levels_ref,
                                    vocab_ids_ref,
                                    expr_ids_ref,
                                    grammar_ids_ref,
                                    role_map_ref,
                                ),
                            ));
                        }
                        local
                    }));
                }

                let mut slots: Vec<Option<SectionStatsOut<'_>>> =
                    (0..sec_count).map(|_| None).collect();
                loop {
                    let i = next_idx_ref.fetch_add(1, Ordering::Relaxed);
                    if i >= sec_count {
                        break;
                    }
                    slots[i] = Some(compute_section_stats(
                        &sections[i],
                        shell_levels_ref,
                        vocab_ids_ref,
                        expr_ids_ref,
                        grammar_ids_ref,
                        role_map_ref,
                    ));
                }
                for h in handles {
                    for (i, out) in h.join().expect("section stats worker panicked") {
                        slots[i] = Some(out);
                    }
                }
                slots
            });

            slots
                .into_iter()
                .map(|s| s.expect("every section index computed"))
                .collect()
        };

        let mut used_vocab: HashSet<&str> = HashSet::with_capacity(vocab_ids.len());
        let mut used_expr: HashSet<&str> = HashSet::with_capacity(expr_ids.len());
        let mut used_grammar: HashSet<&str> = HashSet::with_capacity(grammar_ids.len());

        for out in section_outputs {
            stats.unit_count += out.summary.unit_count;
            stats.lesson_count += out.summary.lesson_count;
            stats.empty_lesson_count += out.summary.empty_lesson_count;
            stats.total_items += out.summary.item_count;
            for (k, &v) in &out.summary.template_counts {
                if let Some(slot) = stats.template_counts.get_mut(k.as_str()) {
                    *slot += v;
                } else {
                    stats.template_counts.insert(k.clone(), v);
                }
            }
            for (k, &v) in &out.summary.interaction_counts {
                if let Some(slot) = stats.interaction_counts.get_mut(k.as_str()) {
                    *slot += v;
                } else {
                    stats.interaction_counts.insert(k.clone(), v);
                }
            }
            used_vocab.extend(out.used_vocab);
            used_expr.extend(out.used_expr);
            used_grammar.extend(out.used_grammar);
            stats.sections.push(out.summary);
        }

        stats.vocab_referenced = used_vocab.len();
        stats.expression_referenced = used_expr.len();
        stats.grammar_referenced = used_grammar.len();
        stats
    }

    pub fn coverage_pct(used: usize, total: usize) -> f32 {
        if total == 0 {
            0.0
        } else {
            (used as f32 / total as f32) * 100.0
        }
    }

    pub fn to_markdown(&self, language: &str) -> String {
        let mut out = String::with_capacity(512 + self.sections.len() * 160);
        let _ = writeln!(out, "# 课程总览 ({})\n", language);
        let _ = writeln!(
            out,
            "- **结构**: {} Sections · {} Units · {} Lessons（空课时 {}）· {} 题/页",
            self.section_count,
            self.unit_count,
            self.lesson_count,
            self.empty_lesson_count,
            self.total_items
        );
        let _ = writeln!(
            out,
            "- **校验**: {} 错误 · {} 警告",
            self.error_count, self.warning_count
        );
        let _ = writeln!(
            out,
            "- **资源覆盖率**: 词汇 {}/{} ({:.1}%) · 表达 {}/{} ({:.1}%) · 语法 {}/{} ({:.1}%)\n",
            self.vocab_referenced,
            self.vocab_total,
            Self::coverage_pct(self.vocab_referenced, self.vocab_total),
            self.expression_referenced,
            self.expression_total,
            Self::coverage_pct(self.expression_referenced, self.expression_total),
            self.grammar_referenced,
            self.grammar_total,
            Self::coverage_pct(self.grammar_referenced, self.grammar_total),
        );

        if !self.template_counts.is_empty() {
            out.push_str("## 课型分布\n\n");
            for (tpl, count) in &self.template_counts {
                let label = TemplateType::from_str_lossy(tpl).label();
                let _ = writeln!(out, "- {} (`{}`): {}", label, tpl, count);
            }
            out.push('\n');
        }

        out.push_str("## 章节明细\n\n");
        for sec in &self.sections {
            if sec.level.is_empty() {
                let _ = writeln!(
                    out,
                    "### {} (`{}`) · 质量 {:.2} ({})\n",
                    sec.name, sec.id, sec.quality_mean, sec.quality_badge
                );
            } else {
                let _ = writeln!(
                    out,
                    "### {} (`{}`) [{}] · 质量 {:.2} ({})\n",
                    sec.name, sec.id, sec.level, sec.quality_mean, sec.quality_badge
                );
            }
            let _ = writeln!(
                out,
                "- {} Units · {} Lessons（空 {}）· {} 题/页",
                sec.unit_count, sec.lesson_count, sec.empty_lesson_count, sec.item_count
            );
            if !sec.interaction_counts.is_empty() {
                out.push_str("- 题型构成: ");
                for (i, (k, v)) in sec.interaction_counts.iter().enumerate() {
                    if i > 0 {
                        out.push_str(" · ");
                    }
                    let label = InteractionType::from_str_opt(k)
                        .map(|t| t.label())
                        .unwrap_or(k.as_str());
                    let _ = write!(out, "{label} {v}");
                }
                out.push('\n');
            }
            out.push('\n');
        }
        out
    }

    /// Export full hierarchical Markdown including Unit / Lesson rows with optional search & template filters
    /// (mirrors `overview_stats.py:export_markdown`).
    pub fn to_markdown_with_hierarchy(
        &self,
        bundle: &CourseBundle,
        search_filter: &str,
        template_filter: Option<&str>,
    ) -> String {
        let mut out = self.to_markdown(&bundle.index.language);
        let q = search_filter.trim().to_lowercase();
        let has_q = !q.is_empty();
        out.push_str("## 课时清单\n\n");
        for sec in &bundle.sections {
            let sec_matches = !has_q
                || sec.name.to_lowercase().contains(&q)
                || sec.id.to_lowercase().contains(&q);
            let mut sec_lines = Vec::new();
            for u in &sec.units {
                let unit_matches = sec_matches
                    || u.name.to_lowercase().contains(&q)
                    || u.id.to_lowercase().contains(&q);
                let mut u_lines = Vec::new();
                for l in &u.lessons {
                    let tpl_type = l.template_type();
                    if let Some(tf) = template_filter {
                        if tpl_type.as_str() != tf {
                            continue;
                        }
                    }
                    if !unit_matches
                        && !l.name.to_lowercase().contains(&q)
                        && !l.id.to_lowercase().contains(&q)
                    {
                        continue;
                    }
                    let item_cnt = l.item_count();
                    let empty_tag = if lesson_is_empty_given_count(l, item_cnt, tpl_type) {
                        "（空）"
                    } else {
                        ""
                    };
                    u_lines.push(format!(
                        "  - `{}` {} [{}] — {} 题/页{}",
                        l.id,
                        l.name,
                        tpl_type.label(),
                        item_cnt,
                        empty_tag
                    ));
                }
                if !u_lines.is_empty() {
                    sec_lines.push(format!("- **{}** (`{}`)", u.name, u.id));
                    sec_lines.extend(u_lines);
                }
            }
            if !sec_lines.is_empty() {
                let _ = writeln!(out, "### {} (`{}`)\n", sec.name, sec.id);
                for line in sec_lines {
                    out.push_str(&line);
                    out.push('\n');
                }
                out.push('\n');
            }
        }
        out
    }
}
