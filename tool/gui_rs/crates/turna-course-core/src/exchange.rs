//! Resource exchange: CSV import/export for all 3 tables, duplicate/conflict detection,
//! and unified JSON Resource Pack export/import.
//!
//! Mirrors `retired-python-gui/src/backend/course_exchange.py` and `tool/course_cli.py`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::io::{decode_utf8_or_gbk, parse_csv_tags, CourseError};
use crate::model::{CourseBundle, ExpressionEntry, GrammarPoint, VocabEntry};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateTerm {
    pub table: String,
    pub id: String,
    pub term: String,
    pub duplicate_in: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermConflict {
    pub term: String,
    pub vocab_id: String,
    pub vocab_translation: String,
    pub expr_id: String,
    pub expr_translation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ResourcePack {
    #[serde(default)]
    pub vocab: Vec<VocabEntry>,
    #[serde(default)]
    pub expressions: Vec<ExpressionEntry>,
    #[serde(default)]
    pub grammar_points: Vec<GrammarPoint>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResourcePackImportCounts {
    pub vocab: usize,
    pub expressions: usize,
    pub grammar_points: usize,
}

/// Detect duplicate terms across `vocab` and `expressions` (case-insensitive).
pub fn detect_duplicates(bundle: &CourseBundle) -> Vec<DuplicateTerm> {
    let mut seen: HashMap<String, String> = HashMap::new();
    let mut dupes = Vec::new();

    for v in &bundle.vocab {
        let raw_term = if !v.term.trim().is_empty() {
            v.term.as_str()
        } else {
            v.extra.get("source").and_then(Value::as_str).unwrap_or("")
        };
        let term = raw_term.trim().to_lowercase();
        if term.is_empty() {
            continue;
        }
        if let Some(first) = seen.get(&term) {
            dupes.push(DuplicateTerm {
                table: "vocab".to_string(),
                id: v.id.clone(),
                term,
                duplicate_in: first.clone(),
            });
        } else {
            seen.insert(term, format!("vocab:{}", v.id));
        }
    }

    for e in &bundle.expressions {
        let raw_term = if !e.term.trim().is_empty() {
            e.term.as_str()
        } else {
            e.extra.get("source").and_then(Value::as_str).unwrap_or("")
        };
        let term = raw_term.trim().to_lowercase();
        if term.is_empty() {
            continue;
        }
        if let Some(first) = seen.get(&term) {
            dupes.push(DuplicateTerm {
                table: "expressions".to_string(),
                id: e.id.clone(),
                term,
                duplicate_in: first.clone(),
            });
        } else {
            seen.insert(term, format!("expressions:{}", e.id));
        }
    }

    dupes
}

/// Detect terms that appear in both `vocab` and `expressions` with different translations.
pub fn detect_term_conflicts(bundle: &CourseBundle) -> Vec<TermConflict> {
    let mut vocab_by_term: HashMap<String, &VocabEntry> = HashMap::new();
    for v in &bundle.vocab {
        let t = v.term.trim().to_lowercase();
        if !t.is_empty() {
            vocab_by_term.entry(t).or_insert(v);
        }
    }

    let mut conflicts = Vec::new();
    for e in &bundle.expressions {
        let t = e.term.trim().to_lowercase();
        if let Some(v) = vocab_by_term.get(&t) {
            let vt = v.translation.trim();
            let et = e.translation.trim();
            if !vt.is_empty() && !et.is_empty() && vt != et {
                conflicts.push(TermConflict {
                    term: v.term.clone(),
                    vocab_id: v.id.clone(),
                    vocab_translation: vt.to_string(),
                    expr_id: e.id.clone(),
                    expr_translation: et.to_string(),
                });
            }
        }
    }
    conflicts
}

/// Export expressions to UTF-8 CSV matching `tool/course_cli.py`:
/// `id,term,translation,pronunciation,audioAsset,tags`.
pub fn export_expressions_csv(
    expressions: &[ExpressionEntry],
    path: impl AsRef<Path>,
) -> Result<(), CourseError> {
    let mut wtr =
        csv::Writer::from_path(path.as_ref()).map_err(|e| CourseError::Csv(e.to_string()))?;
    wtr.write_record([
        "id",
        "term",
        "translation",
        "pronunciation",
        "audioAsset",
        "tags",
    ])
    .map_err(|e| CourseError::Csv(e.to_string()))?;
    let mut sorted: Vec<&ExpressionEntry> = expressions.iter().collect();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    for e in sorted {
        let audio = e
            .extra
            .get("audioAsset")
            .and_then(Value::as_str)
            .unwrap_or("");
        wtr.write_record([
            e.id.as_str(),
            e.term.as_str(),
            e.translation.as_str(),
            e.pronunciation.as_deref().unwrap_or(""),
            audio,
            &e.tags.join(", "),
        ])
        .map_err(|e| CourseError::Csv(e.to_string()))?;
    }
    wtr.flush().map_err(|e| CourseError::Io {
        path: path.as_ref().to_path_buf(),
        source: e,
    })?;
    Ok(())
}

/// Import expressions from CSV (UTF-8 with optional BOM, or GBK), merging by `id`.
pub fn import_expressions_csv(
    existing: &[ExpressionEntry],
    path: impl AsRef<Path>,
) -> Result<(Vec<ExpressionEntry>, usize), CourseError> {
    let raw = fs::read(path.as_ref()).map_err(|e| CourseError::Io {
        path: path.as_ref().to_path_buf(),
        source: e,
    })?;
    let text = decode_utf8_or_gbk(&raw)?;
    let mut rdr = csv::Reader::from_reader(text.as_bytes());
    let headers = rdr
        .headers()
        .map_err(|e| CourseError::Csv(e.to_string()))?
        .clone();
    let col = |names: &[&str]| -> Option<usize> {
        headers
            .iter()
            .position(|h| names.iter().any(|n| h.trim().eq_ignore_ascii_case(n)))
    };
    let i_id = col(&["id"]);
    let i_term = col(&["term", "source", "expression"]);
    let i_trans = col(&["translation", "meaning"]);
    let i_pron = col(&["pronunciation"]);
    let i_audio = col(&["audioAsset", "audio_asset", "audio"]);
    let i_tags = col(&["tags"]);
    let i_level = col(&["level"]);
    if i_term.is_none() && i_id.is_none() {
        return Err(CourseError::Csv("CSV 缺少必需列 `id` 或 `term`".to_string()));
    }

    let mut merged = existing.to_vec();
    let mut idx_by_id: HashMap<String, usize> = merged
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.clone(), i))
        .collect();
    let mut touched = 0usize;

    for (row_idx, rec) in rdr.records().enumerate() {
        let rec = rec.map_err(|e| CourseError::Csv(e.to_string()))?;
        let get = |idx: Option<usize>| -> String {
            idx.and_then(|i| rec.get(i))
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let raw_id = get(i_id);
        let term = get(i_term);
        if term.is_empty() && raw_id.is_empty() {
            continue;
        }
        if term.is_empty() && !idx_by_id.contains_key(&raw_id) {
            return Err(CourseError::Csv(format!(
                "第 {} 行表达 term 不能为空",
                row_idx + 2
            )));
        }
        let id = if raw_id.is_empty() {
            CourseBundle::next_short_id("e")
        } else {
            raw_id
        };
        let translation = get(i_trans);
        let pronunciation = {
            let s = get(i_pron);
            if s.is_empty() {
                None
            } else {
                Some(s)
            }
        };
        let audio = get(i_audio);
        let tags = parse_csv_tags(&get(i_tags));
        let level = {
            let s = get(i_level);
            if s.is_empty() {
                None
            } else {
                if !crate::pedagogy::is_valid_cefr_level(&s) {
                    return Err(CourseError::Csv(format!(
                        "第 {} 行表达 level「{s}」不是有效 CEFR 等级",
                        row_idx + 2
                    )));
                }
                Some(s)
            }
        };
        if let Some(&pos) = idx_by_id.get(&id) {
            if !term.is_empty() {
                merged[pos].term = term;
            }
            if i_trans.is_some() {
                merged[pos].translation = translation;
            }
            if i_pron.is_some() {
                merged[pos].pronunciation = pronunciation;
            }
            if i_tags.is_some() {
                merged[pos].tags = tags;
            }
            if i_level.is_some() {
                merged[pos].level = level;
            }
            if i_audio.is_some() {
                if audio.is_empty() {
                    merged[pos].extra.remove("audioAsset");
                } else {
                    merged[pos]
                        .extra
                        .insert("audioAsset".to_string(), Value::String(audio));
                }
            }
        } else {
            let mut extra = BTreeMap::new();
            if !audio.is_empty() {
                extra.insert("audioAsset".to_string(), Value::String(audio));
            }
            idx_by_id.insert(id.clone(), merged.len());
            merged.push(ExpressionEntry {
                id,
                term,
                translation,
                pronunciation,
                tags,
                level,
                extra,
            });
        }
        touched += 1;
    }
    Ok((merged, touched))
}

/// Export grammar points to UTF-8 CSV matching `tool/course_cli.py`:
/// `id,title,explanation,exampleExpressionIds,exampleSentenceIds`.
pub fn export_grammar_csv(
    grammar_points: &[GrammarPoint],
    path: impl AsRef<Path>,
) -> Result<(), CourseError> {
    let mut wtr =
        csv::Writer::from_path(path.as_ref()).map_err(|e| CourseError::Csv(e.to_string()))?;
    wtr.write_record([
        "id",
        "title",
        "explanation",
        "exampleExpressionIds",
        "exampleSentenceIds",
    ])
    .map_err(|e| CourseError::Csv(e.to_string()))?;
    let mut sorted: Vec<&GrammarPoint> = grammar_points.iter().collect();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    for g in sorted {
        wtr.write_record([
            g.id.as_str(),
            g.title.as_str(),
            g.explanation.as_str(),
            &g.example_expression_ids.join(", "),
            &g.example_sentence_ids.join(", "),
        ])
        .map_err(|e| CourseError::Csv(e.to_string()))?;
    }
    wtr.flush().map_err(|e| CourseError::Io {
        path: path.as_ref().to_path_buf(),
        source: e,
    })?;
    Ok(())
}

/// Import grammar points from CSV (UTF-8 with optional BOM, or GBK), merging by `id`.
pub fn import_grammar_csv(
    existing: &[GrammarPoint],
    path: impl AsRef<Path>,
) -> Result<(Vec<GrammarPoint>, usize), CourseError> {
    let raw = fs::read(path.as_ref()).map_err(|e| CourseError::Io {
        path: path.as_ref().to_path_buf(),
        source: e,
    })?;
    let text = decode_utf8_or_gbk(&raw)?;
    let mut rdr = csv::Reader::from_reader(text.as_bytes());
    let headers = rdr
        .headers()
        .map_err(|e| CourseError::Csv(e.to_string()))?
        .clone();
    let col = |names: &[&str]| -> Option<usize> {
        headers
            .iter()
            .position(|h| names.iter().any(|n| h.trim().eq_ignore_ascii_case(n)))
    };
    let i_id = col(&["id"]);
    let i_title = col(&["title", "name"]);
    let i_explanation = col(&["explanation", "summary", "description"]);
    let i_ex_expr = col(&["exampleExpressionIds", "example_expression_ids"]);
    let i_ex_sent = col(&["exampleSentenceIds", "example_sentence_ids"]);
    let i_level = col(&["level"]);
    if i_title.is_none() && i_id.is_none() {
        return Err(CourseError::Csv("CSV 缺少必需列 `id` 或 `title`".to_string()));
    }

    let mut merged = existing.to_vec();
    let mut idx_by_id: HashMap<String, usize> = merged
        .iter()
        .enumerate()
        .map(|(i, g)| (g.id.clone(), i))
        .collect();
    let mut touched = 0usize;

    for (row_idx, rec) in rdr.records().enumerate() {
        let rec = rec.map_err(|e| CourseError::Csv(e.to_string()))?;
        let get = |idx: Option<usize>| -> String {
            idx.and_then(|i| rec.get(i))
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let raw_id = get(i_id);
        let title = get(i_title);
        if title.is_empty() && raw_id.is_empty() {
            continue;
        }
        if title.is_empty() && !idx_by_id.contains_key(&raw_id) {
            return Err(CourseError::Csv(format!(
                "第 {} 行语法 title 不能为空",
                row_idx + 2
            )));
        }
        let id = if raw_id.is_empty() {
            CourseBundle::next_short_id("g")
        } else {
            raw_id
        };
        let explanation = get(i_explanation);
        let example_expression_ids = parse_csv_tags(&get(i_ex_expr));
        let example_sentence_ids = parse_csv_tags(&get(i_ex_sent));
        let level = {
            let s = get(i_level);
            if s.is_empty() {
                None
            } else {
                if !crate::pedagogy::is_valid_cefr_level(&s) {
                    return Err(CourseError::Csv(format!(
                        "第 {} 行语法 level「{s}」不是有效 CEFR 等级",
                        row_idx + 2
                    )));
                }
                Some(s)
            }
        };
        if let Some(&pos) = idx_by_id.get(&id) {
            if !title.is_empty() {
                merged[pos].title = title;
            }
            if i_explanation.is_some() {
                merged[pos].explanation = explanation;
            }
            if i_ex_expr.is_some() {
                merged[pos].example_expression_ids = example_expression_ids;
            }
            if i_ex_sent.is_some() {
                merged[pos].example_sentence_ids = example_sentence_ids;
            }
            if i_level.is_some() {
                merged[pos].level = level;
            }
        } else {
            idx_by_id.insert(id.clone(), merged.len());
            merged.push(GrammarPoint {
                id,
                title,
                explanation,
                example_expression_ids,
                example_sentence_ids,
                practice_items: Vec::new(),
                level,
                extra: BTreeMap::new(),
            });
        }
        touched += 1;
    }
    Ok((merged, touched))
}

#[derive(Serialize)]
struct ResourcePackRef<'a> {
    vocab: &'a [VocabEntry],
    expressions: &'a [ExpressionEntry],
    grammar_points: &'a [GrammarPoint],
}

/// Export all 3 resource tables as a unified JSON Resource Pack atomically.
pub fn export_resource_pack(
    bundle: &CourseBundle,
    path: impl AsRef<Path>,
) -> Result<(), CourseError> {
    let pack = ResourcePackRef {
        vocab: &bundle.vocab,
        expressions: &bundle.expressions,
        grammar_points: &bundle.grammar_points,
    };
    crate::io::write_json_atomic(path.as_ref(), &pack)
}

/// Import a unified JSON Resource Pack into `bundle` (merge by ID or full replace).
pub fn import_resource_pack(
    bundle: &mut CourseBundle,
    path: impl AsRef<Path>,
    replace: bool,
) -> Result<ResourcePackImportCounts, CourseError> {
    let text = fs::read_to_string(path.as_ref()).map_err(|e| CourseError::Io {
        path: path.as_ref().to_path_buf(),
        source: e,
    })?;
    let trimmed = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let pack: ResourcePack = serde_json::from_str(trimmed).map_err(|e| CourseError::JsonParse {
        path: path.as_ref().to_path_buf(),
        source: e,
    })?;
    let mut counts = ResourcePackImportCounts::default();

    if replace {
        counts.vocab = pack.vocab.len();
        counts.expressions = pack.expressions.len();
        counts.grammar_points = pack.grammar_points.len();
        bundle.vocab = pack.vocab;
        bundle.expressions = pack.expressions;
        bundle.grammar_points = pack.grammar_points;
        return Ok(counts);
    }

    let mut existing_v: HashSet<String> = bundle.vocab.iter().map(|v| v.id.clone()).collect();
    for v in pack.vocab {
        if !v.id.is_empty() && existing_v.insert(v.id.clone()) {
            bundle.vocab.push(v);
            counts.vocab += 1;
        }
    }

    let mut existing_e: HashSet<String> = bundle.expressions.iter().map(|e| e.id.clone()).collect();
    for e in pack.expressions {
        if !e.id.is_empty() && existing_e.insert(e.id.clone()) {
            bundle.expressions.push(e);
            counts.expressions += 1;
        }
    }

    let mut existing_g: HashSet<String> = bundle
        .grammar_points
        .iter()
        .map(|g| g.id.clone())
        .collect();
    for g in pack.grammar_points {
        if !g.id.is_empty() && existing_g.insert(g.id.clone()) {
            bundle.grammar_points.push(g);
            counts.grammar_points += 1;
        }
    }

    Ok(counts)
}
