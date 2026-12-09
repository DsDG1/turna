//! Pure-Rust overview statistics and hierarchical Markdown export.
//!
//! Mirrors `tool/gui/src/backend/overview_stats.py`.

use std::collections::{BTreeMap, BTreeSet};

use crate::health::compute_section_quality_mean;
use crate::model::CourseBundle;
use crate::schema::{InteractionType, TemplateType};
use crate::validator::{Problem, ProblemLevel};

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

impl OverviewStats {
    pub fn compute(bundle: &CourseBundle, problems: &[Problem]) -> Self {
        let mut stats = OverviewStats {
            section_count: bundle.sections.len(),
            vocab_total: bundle.vocab.len(),
            expression_total: bundle.expressions.len(),
            grammar_total: bundle.grammar_points.len(),
            ..Default::default()
        };

        for p in problems {
            match p.level {
                ProblemLevel::Error => stats.error_count += 1,
                ProblemLevel::Warning => stats.warning_count += 1,
            }
        }

        let vocab_ids: BTreeSet<&str> = bundle.vocab.iter().map(|v| v.id.as_str()).collect();
        let expr_ids: BTreeSet<&str> = bundle.expressions.iter().map(|e| e.id.as_str()).collect();
        let grammar_ids: BTreeSet<&str> = bundle
            .grammar_points
            .iter()
            .map(|g| g.id.as_str())
            .collect();

        let mut used_vocab = BTreeSet::new();
        let mut used_expr = BTreeSet::new();
        let mut used_grammar = BTreeSet::new();

        for section in &bundle.sections {
            let shell_level = bundle
                .index
                .sections
                .iter()
                .find(|s| s.id == section.id)
                .and_then(|s| s.level.clone());
            let level = section.level.clone().or(shell_level).unwrap_or_default();

            let quality_mean = compute_section_quality_mean(section, &bundle.vocab);
            let quality_badge = if quality_mean >= 0.80 {
                "ok"
            } else if quality_mean >= 0.65 {
                "warning"
            } else {
                "error"
            }
            .to_string();

            let mut sec_summary = SectionSummary {
                id: section.id.clone(),
                name: section.name.clone(),
                level,
                unit_count: section.units.len(),
                quality_mean,
                quality_badge,
                ..Default::default()
            };

            stats.unit_count += section.units.len();

            for unit in &section.units {
                sec_summary.lesson_count += unit.lessons.len();
                stats.lesson_count += unit.lessons.len();

                for lesson in &unit.lessons {
                    let tpl = lesson.template_type().as_str().to_string();
                    *stats.template_counts.entry(tpl.clone()).or_insert(0) += 1;
                    *sec_summary.template_counts.entry(tpl).or_insert(0) += 1;

                    let items = lesson.item_count();
                    sec_summary.item_count += items;
                    stats.total_items += items;
                    if lesson.is_empty() {
                        sec_summary.empty_lesson_count += 1;
                        stats.empty_lesson_count += 1;
                    }

                    for rt in lesson.collect_interaction_types() {
                        *sec_summary.interaction_counts.entry(rt.clone()).or_insert(0) += 1;
                        *stats.interaction_counts.entry(rt).or_insert(0) += 1;
                    }

                    let refs = lesson.collect_resource_refs();
                    for w in refs.words {
                        if vocab_ids.contains(w.as_str()) {
                            used_vocab.insert(w);
                        }
                    }
                    for e in refs.expressions {
                        if expr_ids.contains(e.as_str()) {
                            used_expr.insert(e);
                        }
                    }
                    for g in refs.grammar_points {
                        if grammar_ids.contains(g.as_str()) {
                            used_grammar.insert(g);
                        }
                    }
                }
            }

            stats.sections.push(sec_summary);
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
        let mut out = String::new();
        out.push_str(&format!("# 课程总览 ({})\n\n", language));
        out.push_str(&format!(
            "- **结构**: {} Sections · {} Units · {} Lessons（空课时 {}）· {} 题/页\n",
            self.section_count,
            self.unit_count,
            self.lesson_count,
            self.empty_lesson_count,
            self.total_items
        ));
        out.push_str(&format!(
            "- **校验**: {} 错误 · {} 警告\n",
            self.error_count, self.warning_count
        ));
        out.push_str(&format!(
            "- **资源覆盖率**: 词汇 {}/{} ({:.1}%) · 表达 {}/{} ({:.1}%) · 语法 {}/{} ({:.1}%)\n\n",
            self.vocab_referenced,
            self.vocab_total,
            Self::coverage_pct(self.vocab_referenced, self.vocab_total),
            self.expression_referenced,
            self.expression_total,
            Self::coverage_pct(self.expression_referenced, self.expression_total),
            self.grammar_referenced,
            self.grammar_total,
            Self::coverage_pct(self.grammar_referenced, self.grammar_total),
        ));

        if !self.template_counts.is_empty() {
            out.push_str("## 课型分布\n\n");
            for (tpl, count) in &self.template_counts {
                let label = TemplateType::from_str_lossy(tpl).label();
                out.push_str(&format!("- {} (`{}`): {}\n", label, tpl, count));
            }
            out.push('\n');
        }

        out.push_str("## 章节明细\n\n");
        for sec in &self.sections {
            let level_tag = if sec.level.is_empty() {
                String::new()
            } else {
                format!(" [{}]", sec.level)
            };
            out.push_str(&format!(
                "### {} (`{}`){} · 质量 {:.2} ({})\n\n",
                sec.name, sec.id, level_tag, sec.quality_mean, sec.quality_badge
            ));
            out.push_str(&format!(
                "- {} Units · {} Lessons（空 {}）· {} 题/页\n",
                sec.unit_count, sec.lesson_count, sec.empty_lesson_count, sec.item_count
            ));
            if !sec.interaction_counts.is_empty() {
                let parts: Vec<String> = sec
                    .interaction_counts
                    .iter()
                    .map(|(k, v)| {
                        let label = InteractionType::from_str_opt(k)
                            .map(|t| t.label())
                            .unwrap_or(k.as_str());
                        format!("{label} {v}")
                    })
                    .collect();
                out.push_str(&format!("- 题型构成: {}\n", parts.join(" · ")));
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
        out.push_str("## 课时清单\n\n");
        for sec in &bundle.sections {
            let mut sec_lines = Vec::new();
            for u in &sec.units {
                let mut u_lines = Vec::new();
                for l in &u.lessons {
                    let tpl = l.template_type().as_str();
                    if let Some(tf) = template_filter {
                        if tpl != tf {
                            continue;
                        }
                    }
                    if !q.is_empty()
                        && !sec.name.to_lowercase().contains(&q)
                        && !sec.id.to_lowercase().contains(&q)
                        && !u.name.to_lowercase().contains(&q)
                        && !u.id.to_lowercase().contains(&q)
                        && !l.name.to_lowercase().contains(&q)
                        && !l.id.to_lowercase().contains(&q)
                    {
                        continue;
                    }
                    let empty_tag = if l.is_empty() { "（空）" } else { "" };
                    u_lines.push(format!(
                        "  - `{}` {} [{}] — {} 题/页{}",
                        l.id,
                        l.name,
                        l.template_type().label(),
                        l.item_count(),
                        empty_tag
                    ));
                }
                if !u_lines.is_empty() {
                    sec_lines.push(format!("- **{}** (`{}`)", u.name, u.id));
                    sec_lines.extend(u_lines);
                }
            }
            if !sec_lines.is_empty() {
                out.push_str(&format!("### {} (`{}`)\n\n", sec.name, sec.id));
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
