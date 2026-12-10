//! Grounded knowledge pool counters & draft coverage analytics.
//!
//! Mirrors `tool/gui/src/backend/grounded_stats.py`: computes both pool recall
//! (`covered_count / pool_total`) and draft precision (`in_pool / draft_total`,
//! `outside_pool`, and `new_tagged` outside pool without double-counting pool items).

use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use turna_course_core::{fold_turkish, Section};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolKindCounts {
    pub vocab: usize,
    pub expressions: usize,
    pub grammar: usize,
    pub total: usize,
}

/// Count items by kind in a grounded pool JSON, supporting both object shape
/// (`{"vocab": [...], "expressions": [...], "grammarPoints": [...]}`) and Python
/// flat list shape (`[{"_kind": "word", ...}, ...]`).
pub fn count_pool_kinds(pool: &Value) -> PoolKindCounts {
    if let Some(arr) = pool.as_array() {
        let mut vocab = 0usize;
        let mut expressions = 0usize;
        let mut grammar = 0usize;
        for e in arr {
            let Some(obj) = e.as_object() else {
                continue;
            };
            let kind = obj
                .get("_kind")
                .or_else(|| obj.get("resource_type"))
                .and_then(Value::as_str)
                .unwrap_or("");
            match kind {
                "word" | "words" | "vocab" => vocab += 1,
                "expression" | "expressions" => expressions += 1,
                "grammar" | "grammarPoint" | "grammarPoints" => grammar += 1,
                _ if obj.contains_key("term") && !obj.contains_key("title") => vocab += 1,
                _ if obj.contains_key("title") => grammar += 1,
                _ => vocab += 1,
            }
        }
        return PoolKindCounts {
            vocab,
            expressions,
            grammar,
            total: vocab + expressions + grammar,
        };
    }

    let vocab = pool
        .get("vocab")
        .or_else(|| pool.get("words"))
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let expressions = pool
        .get("expressions")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let grammar = pool
        .get("grammarPoints")
        .or_else(|| pool.get("grammar"))
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    PoolKindCounts {
        vocab,
        expressions,
        grammar,
        total: vocab + expressions + grammar,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DraftCoverageReport {
    pub pool_total: usize,
    pub covered_count: usize,
    pub coverage_ratio: f32,
    pub missing_terms: Vec<String>,
    pub new_tag_count: usize,
    pub review_tag_count: usize,
    /// Draft precision fields aligned with `backend/grounded_stats.py`
    #[serde(default)]
    pub draft_words: usize,
    #[serde(default)]
    pub draft_expressions: usize,
    #[serde(default)]
    pub draft_grammar: usize,
    #[serde(default)]
    pub draft_total: usize,
    #[serde(default)]
    pub in_pool: usize,
    #[serde(default)]
    pub outside_pool: usize,
    #[serde(default)]
    pub new_tagged: usize,
    #[serde(default)]
    pub draft_precision: f32,
}

fn entry_has_new_tag(entry: &Value) -> bool {
    entry
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| {
            tags.iter()
                .filter_map(Value::as_str)
                .any(|t| t.trim().eq_ignore_ascii_case("new"))
        })
}

/// Compute how well a generated `Section` covers the selected grounded knowledge pool:
/// - Pool recall (`covered_count / pool_total`, matching IDs and Turkish-folded terms)
/// - Draft precision (`in_pool / draft_total`, `outside_pool`, and `new_tagged` strictly
///   among `outside_pool` draft entries without double-counting pool items).
pub fn compute_draft_coverage(section: &Section, pool: &Value) -> DraftCoverageReport {
    let raw_sec = serde_json::to_string(section).unwrap_or_default();
    let folded_sec = fold_turkish(&raw_sec);

    let mut targets: Vec<(String, String)> = Vec::new(); // (id, display_term)
    let mut pool_ids: HashSet<String> = HashSet::new();
    let mut seen_pool_targets: HashSet<(String, String)> = HashSet::new();
    let mut new_tag_count = 0usize;
    let mut review_tag_count = 0usize;

    let mut push_pool_item = |item: &Value, name_key: &str| {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let term = item
            .get(name_key)
            .or_else(|| item.get("term"))
            .or_else(|| item.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if !id.is_empty() {
            pool_ids.insert(id.clone());
        }
        let dedup_key = (id.clone(), fold_turkish(&term));
        if (!id.is_empty() || !term.is_empty()) && seen_pool_targets.insert(dedup_key) {
            if let Some(tag) = item.get("tag").and_then(Value::as_str) {
                if tag.eq_ignore_ascii_case("new") {
                    new_tag_count += 1;
                } else if tag.eq_ignore_ascii_case("review") {
                    review_tag_count += 1;
                }
            }
            targets.push((id, term));
        }
    };

    if let Some(arr) = pool.as_array() {
        for item in arr {
            let name_key = if item.get("title").is_some() {
                "title"
            } else {
                "term"
            };
            push_pool_item(item, name_key);
        }
    } else {
        for (key, name_key) in [
            ("vocab", "term"),
            ("words", "term"),
            ("expressions", "term"),
            ("grammarPoints", "title"),
            ("grammar", "title"),
        ] {
            if let Some(arr) = pool.get(key).and_then(Value::as_array) {
                for item in arr {
                    push_pool_item(item, name_key);
                }
            }
        }
    }

    // Compare draft top-level embedded resources (`words`, `expressions`, `grammarPoints`)
    // against `pool_ids` (matching `backend/grounded_stats.py:draft_coverage`).
    let mut draft_words = 0usize;
    let mut draft_expressions = 0usize;
    let mut draft_grammar = 0usize;
    let mut in_pool = 0usize;
    let mut outside_pool = 0usize;
    let mut new_tagged = 0usize;

    for (bucket_idx, key) in ["words", "expressions", "grammarPoints"]
        .into_iter()
        .enumerate()
    {
        if let Some(arr) = section.extra.get(key).and_then(Value::as_array) {
            for entry in arr {
                if !entry.is_object() {
                    continue;
                }
                match bucket_idx {
                    0 => draft_words += 1,
                    1 => draft_expressions += 1,
                    _ => draft_grammar += 1,
                }
                let eid = entry
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if !eid.is_empty() && pool_ids.contains(eid) {
                    in_pool += 1;
                } else {
                    outside_pool += 1;
                    if entry_has_new_tag(entry) {
                        new_tagged += 1;
                    }
                }
            }
        }
    }

    // Add outside-pool `new`-tagged draft items to `new_tag_count` without double-counting pool items
    new_tag_count += new_tagged;

    let draft_total = draft_words + draft_expressions + draft_grammar;
    let draft_precision = if draft_total == 0 {
        0.0
    } else {
        in_pool as f32 / draft_total as f32
    };

    let mut covered = 0usize;
    let mut missing = Vec::new();
    let mut seen_missing = BTreeSet::new();

    for (id, term) in &targets {
        let hit_id = !id.is_empty() && raw_sec.contains(id.as_str());
        let hit_term = !term.is_empty() && folded_sec.contains(&fold_turkish(term));
        if hit_id || hit_term {
            covered += 1;
        } else {
            let label = if !term.is_empty() {
                term.clone()
            } else {
                id.clone()
            };
            if seen_missing.insert(label.clone()) {
                missing.push(label);
            }
        }
    }

    let pool_total = targets.len();
    let coverage_ratio = if pool_total == 0 {
        1.0
    } else {
        covered as f32 / pool_total as f32
    };

    DraftCoverageReport {
        pool_total,
        covered_count: covered,
        coverage_ratio,
        missing_terms: missing,
        new_tag_count,
        review_tag_count,
        draft_words,
        draft_expressions,
        draft_grammar,
        draft_total,
        in_pool,
        outside_pool,
        new_tagged,
        draft_precision,
    }
}

/// One-line coverage summary matching `backend/grounded_stats.py:format_coverage_line`.
pub fn format_coverage_line(report: &DraftCoverageReport) -> String {
    if report.draft_total == 0 {
        return String::new();
    }
    if report.pool_total == 0 {
        return format!("草稿资源 {} 项（自由生成，无资源池约束）", report.draft_total);
    }
    let pct = (report.draft_precision * 100.0).round() as u32;
    let mut line = format!("池内命中 {}/{}（{}%）", report.in_pool, report.draft_total, pct);
    if report.outside_pool > 0 {
        line.push_str(&format!(" · 池外 {}", report.outside_pool));
        if report.new_tagged > 0 {
            line.push_str(&format!("（含 new 标记 {}）", report.new_tagged));
        }
    }
    line
}
