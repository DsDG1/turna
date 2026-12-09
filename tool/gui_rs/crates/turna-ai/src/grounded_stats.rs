//! Grounded knowledge pool counters & draft coverage analytics.
//!
//! Mirrors `tool/gui/src/backend/grounded_stats.py`.

use std::collections::BTreeSet;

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

/// Count items by kind in a grounded pool JSON (`{"vocab": [...], "expressions": [...], "grammarPoints": [...]}`).
pub fn count_pool_kinds(pool: &Value) -> PoolKindCounts {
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
}

/// Compute how well a generated `Section` covers the selected grounded knowledge pool
/// (matching both IDs and Turkish-folded terms across all lesson contents and embedded resources).
pub fn compute_draft_coverage(section: &Section, pool: &Value) -> DraftCoverageReport {
    let raw_sec = serde_json::to_string(section).unwrap_or_default();
    let folded_sec = fold_turkish(&raw_sec);

    let mut targets: Vec<(String, String)> = Vec::new(); // (id, display_term)
    let mut new_tag_count = 0usize;
    let mut review_tag_count = 0usize;

    let mut collect_arr = |key: &str, name_key: &str| {
        if let Some(arr) = pool.get(key).and_then(Value::as_array) {
            for item in arr {
                let id = item
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let term = item
                    .get(name_key)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if let Some(tag) = item.get("tag").and_then(Value::as_str) {
                    if tag.eq_ignore_ascii_case("new") {
                        new_tag_count += 1;
                    } else if tag.eq_ignore_ascii_case("review") {
                        review_tag_count += 1;
                    }
                }
                if !id.is_empty() || !term.is_empty() {
                    targets.push((id, term));
                }
            }
        }
    };

    collect_arr("vocab", "term");
    collect_arr("words", "term");
    collect_arr("expressions", "term");
    collect_arr("grammarPoints", "title");
    collect_arr("grammar", "title");

    // Also count `new` tags on section embedded words if present
    if let Some(words) = section.extra.get("words").and_then(Value::as_array) {
        for w in words {
            if let Some(tags) = w.get("tags").and_then(Value::as_array) {
                if tags.iter().any(|t| t.as_str() == Some("new")) {
                    new_tag_count += 1;
                }
            }
        }
    }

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
    }
}
