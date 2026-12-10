//! Course JSON IO, shell projection, crash-durable atomic staging, backup, and CSV exchange.
//!
//! Mirrors `tool/gui/src/backend/course_io.py` and `tool/course_cli.py` CSV exchange.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::model::{
    CourseBundle, CourseIndex, ExpressionEntry, GrammarPoint, Section, VocabEntry,
};

#[derive(Debug, Error)]
pub enum CourseError {
    #[error("IO 错误 ({path}): {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("JSON 解析错误 ({path}): {source}")]
    JsonParse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("JSON 序列化错误: {0}")]
    JsonSerialize(#[from] serde_json::Error),
    #[error("无效课程目录: {0}")]
    InvalidCourseDir(String),
    #[error("CSV 处理错误: {0}")]
    Csv(String),
    #[error("无法识别文件编码（仅支持 UTF-8 / GBK）")]
    UnknownEncoding,
}

#[derive(Serialize, Deserialize)]
struct VocabFile {
    #[serde(default = "default_one")]
    version: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    language: String,
    #[serde(default)]
    words: Vec<VocabEntry>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Serialize, Deserialize)]
struct ExpressionsFile {
    #[serde(default = "default_one")]
    version: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    language: String,
    #[serde(default)]
    expressions: Vec<ExpressionEntry>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Serialize, Deserialize)]
struct GrammarPointsFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<u32>,
    #[serde(rename = "grammarPoints", default)]
    grammar_points: Vec<GrammarPoint>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

fn default_one() -> u32 {
    1
}

pub fn is_course_dir(path: &Path) -> bool {
    path.join("index.json").is_file()
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, CourseError> {
    let text = fs::read_to_string(path).map_err(|source| CourseError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let trimmed = text.strip_prefix('\u{feff}').unwrap_or(&text);
    serde_json::from_str(trimmed).map_err(|source| CourseError::JsonParse {
        path: path.to_path_buf(),
        source,
    })
}

/// Crash-durable atomic JSON write: sibling `.tmp` → flush + `sync_all()` → `rename`.
/// Mirrors `tool/course_cli.py:save_json`.
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), CourseError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| CourseError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');

    let tmp_name = format!(
        ".{}.{}.tmp",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("file"),
        uuid::Uuid::new_v4().simple()
    );
    let tmp_path = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(tmp_name);

    {
        let mut f = fs::File::create(&tmp_path).map_err(|source| CourseError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        f.write_all(text.as_bytes()).map_err(|source| CourseError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        f.sync_all().map_err(|source| CourseError::Io {
            path: tmp_path.clone(),
            source,
        })?;
    }

    if let Err(rename_err) = fs::rename(&tmp_path, path) {
        // On Windows, `rename` may fail if antivirus holds a handle briefly or across volumes;
        // fall back to copy + cleanup.
        if fs::copy(&tmp_path, path).is_ok() {
            let _ = fs::remove_file(&tmp_path);
        } else {
            let _ = fs::remove_file(&tmp_path);
            return Err(CourseError::Io {
                path: path.to_path_buf(),
                source: rename_err,
            });
        }
    }
    Ok(())
}

/// Mirror `project_section_shells` in `course_io.py`:
/// copy section body fields onto `index.sections` shells without wiping optional
/// shell metadata (`level`, `prerequisiteSectionIds`) when omitted (`None`) on the body.
pub fn project_section_shells(index: &mut CourseIndex, sections: &[Section]) {
    for shell in &mut index.sections {
        if let Some(body) = sections.iter().find(|s| s.id == shell.id) {
            shell.name = body.name.clone();
            shell.description = body.description.clone();
            if let Some(prereqs) = &body.prerequisite_section_ids {
                shell.prerequisite_section_ids = Some(prereqs.clone());
            }
            match &body.level {
                Some(l) if !l.trim().is_empty() => shell.level = Some(l.clone()),
                Some(_) => shell.level = None,
                None => {}
            }
        }
    }
}

pub fn load_course(course_dir: &Path) -> Result<CourseBundle, CourseError> {
    if !is_course_dir(course_dir) {
        return Err(CourseError::InvalidCourseDir(format!(
            "缺少 index.json: {}",
            course_dir.display()
        )));
    }
    let index: CourseIndex = read_json(&course_dir.join("index.json"))?;

    let mut sections = Vec::with_capacity(index.sections.len());
    for shell in &index.sections {
        let sec_path = course_dir.join(&shell.file);
        let mut section: Section = read_json(&sec_path)?;
        // Preserve shell level / prerequisites if omitted in section body so projection doesn't strip them.
        if section.level.is_none() && shell.level.is_some() {
            section.level = shell.level.clone();
        }
        if section.prerequisite_section_ids.is_none() && shell.prerequisite_section_ids.is_some() {
            section.prerequisite_section_ids = shell.prerequisite_section_ids.clone();
        }
        sections.push(section);
    }

    let vocab_path = course_dir.join("vocab.json");
    let (vocab, vocab_version, vocab_extra) = if vocab_path.is_file() {
        let vf: VocabFile = read_json(&vocab_path)?;
        (vf.words, vf.version, vf.extra)
    } else {
        (Vec::new(), 1, BTreeMap::new())
    };

    let expr_path = course_dir.join("expressions.json");
    let (expressions, expressions_version, expressions_extra) = if expr_path.is_file() {
        let ef: ExpressionsFile = read_json(&expr_path)?;
        (ef.expressions, ef.version, ef.extra)
    } else {
        (Vec::new(), 1, BTreeMap::new())
    };

    let gp_path = course_dir.join("grammar_points.json");
    let (grammar_points, grammar_version, grammar_extra) = if gp_path.is_file() {
        let gf: GrammarPointsFile = read_json(&gp_path)?;
        (gf.grammar_points, gf.version, gf.extra)
    } else {
        (Vec::new(), Some(1), BTreeMap::new())
    };

    Ok(CourseBundle {
        index,
        sections,
        vocab,
        expressions,
        grammar_points,
        vocab_version,
        expressions_version,
        grammar_version,
        vocab_extra,
        expressions_extra,
        grammar_extra,
    })
}

pub fn write_files_to_dir(bundle: &CourseBundle, target_dir: &Path) -> Result<(), CourseError> {
    fs::create_dir_all(target_dir.join("sections")).map_err(|source| CourseError::Io {
        path: target_dir.join("sections"),
        source,
    })?;

    let mut index_copy = bundle.index.clone();
    project_section_shells(&mut index_copy, &bundle.sections);

    write_json_atomic(&target_dir.join("index.json"), &index_copy)?;

    for section in &bundle.sections {
        let rel = bundle
            .section_file_rel(&section.id)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(format!("sections/{}.json", section.id)));
        write_json_atomic(&target_dir.join(rel), section)?;
    }

    let language = index_copy.language.clone();
    write_json_atomic(
        &target_dir.join("vocab.json"),
        &VocabFile {
            version: bundle.vocab_version.max(1),
            language: language.clone(),
            words: bundle.vocab.clone(),
            extra: bundle.vocab_extra.clone(),
        },
    )?;
    write_json_atomic(
        &target_dir.join("expressions.json"),
        &ExpressionsFile {
            version: bundle.expressions_version.max(1),
            language,
            expressions: bundle.expressions.clone(),
            extra: bundle.expressions_extra.clone(),
        },
    )?;
    write_json_atomic(
        &target_dir.join("grammar_points.json"),
        &GrammarPointsFile {
            version: bundle.grammar_version,
            grammar_points: bundle.grammar_points.clone(),
            extra: bundle.grammar_extra.clone(),
        },
    )?;

    Ok(())
}

/// Copy all non-hidden `.json` files under `src` into `dst`, then prune old backups.
pub fn backup_json_files(src: &Path, dst: &Path, keep: usize) -> Result<(), CourseError> {
    copy_json_recursive(src, src, dst)?;
    if let Some(backup_root) = dst.parent() {
        prune_old_backups(backup_root, keep);
    }
    Ok(())
}

fn copy_json_recursive(root: &Path, current: &Path, dst_root: &Path) -> Result<(), CourseError> {
    let entries = fs::read_dir(current).map_err(|source| CourseError::Io {
        path: current.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| CourseError::Io {
            path: current.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        if path.is_dir() {
            copy_json_recursive(root, &path, dst_root)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("json") {
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let target = dst_root.join(rel);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|source| CourseError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
            fs::copy(&path, &target).map_err(|source| CourseError::Io {
                path: target,
                source,
            })?;
        }
    }
    Ok(())
}

pub fn prune_old_backups(backup_root: &Path, keep: usize) {
    if keep < 1 || !backup_root.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(backup_root) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && !p
                    .file_name()
                    .map(|n| n.to_string_lossy().starts_with('.'))
                    .unwrap_or(true)
        })
        .collect();
    if dirs.len() <= keep {
        return;
    }
    dirs.sort();
    for old in &dirs[..dirs.len() - keep] {
        let _ = fs::remove_dir_all(old);
    }
}

/// Atomically swap `.json` files from `tmp_dir` into `course_dir` and remove
/// orphan files in `sections/`.
pub fn replace_course_files_with(tmp_dir: &Path, course_dir: &Path) -> Result<(), CourseError> {
    let mut written_rel = BTreeSet::new();
    move_json_recursive(tmp_dir, tmp_dir, course_dir, &mut written_rel)?;

    let sections_dir = course_dir.join("sections");
    if sections_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&sections_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("json") {
                    if let Ok(rel) = path.strip_prefix(course_dir) {
                        if !written_rel.contains(rel) {
                            let _ = fs::remove_file(&path);
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// Best-effort repair if swapping into `course_dir` fails mid-flight (mirrors `course_io.py:_repair_course_dir_after_failure`).
pub fn repair_course_dir_from_snapshot(snapshot: &CourseBundle, course_dir: &Path) -> Result<(), CourseError> {
    let repair_tmp = tempfile::Builder::new()
        .prefix(".turna-repair-")
        .tempdir_in(course_dir)
        .or_else(|_| tempfile::Builder::new().prefix(".turna-repair-").tempdir())
        .map_err(|source| CourseError::Io {
            path: course_dir.to_path_buf(),
            source,
        })?;
    write_files_to_dir(snapshot, repair_tmp.path())?;
    replace_course_files_with(repair_tmp.path(), course_dir)
}

fn move_json_recursive(
    tmp_root: &Path,
    current: &Path,
    course_dir: &Path,
    written_rel: &mut BTreeSet<PathBuf>,
) -> Result<(), CourseError> {
    let entries = fs::read_dir(current).map_err(|source| CourseError::Io {
        path: current.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| CourseError::Io {
            path: current.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        if path.is_dir() {
            move_json_recursive(tmp_root, &path, course_dir, written_rel)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("json") {
            let rel = path.strip_prefix(tmp_root).unwrap_or(&path).to_path_buf();
            let target = course_dir.join(&rel);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|source| CourseError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
            if fs::rename(&path, &target).is_err() {
                fs::copy(&path, &target).map_err(|source| CourseError::Io {
                    path: target.clone(),
                    source,
                })?;
                let _ = fs::remove_file(&path);
            }
            written_rel.insert(rel);
        }
    }
    Ok(())
}

/// Decode raw bytes trying UTF-8 (with optional BOM) first, then GBK.
pub fn decode_utf8_or_gbk(bytes: &[u8]) -> Result<String, CourseError> {
    let stripped = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if let Ok(s) = std::str::from_utf8(stripped) {
        return Ok(s.to_string());
    }
    let (cow, _enc, had_errors) = encoding_rs::GBK.decode(bytes);
    if !had_errors {
        return Ok(cow.into_owned());
    }
    Err(CourseError::UnknownEncoding)
}

/// Parse tags serialized with `, ` (canonical CLI/Python format) or `|` (legacy Rust format).
pub fn parse_csv_tags(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let sep = if trimmed.contains('|') && !trimmed.contains(',') {
        '|'
    } else {
        ','
    };
    trimmed
        .split(sep)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Export vocab to UTF-8 CSV using the exact canonical columns of `tool/course_cli.py`:
/// `id,term,translation,pronunciation,audioAsset,tags,pos` (plus `level` if present).
pub fn export_vocab_csv(vocab: &[VocabEntry], path: &Path) -> Result<(), CourseError> {
    let mut wtr = csv::Writer::from_path(path).map_err(|e| CourseError::Csv(e.to_string()))?;
    wtr.write_record([
        "id",
        "term",
        "translation",
        "pronunciation",
        "audioAsset",
        "tags",
        "pos",
    ])
    .map_err(|e| CourseError::Csv(e.to_string()))?;
    let mut sorted: Vec<&VocabEntry> = vocab.iter().collect();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    for v in sorted {
        let audio = v
            .extra
            .get("audioAsset")
            .and_then(Value::as_str)
            .unwrap_or("");
        let pos = v.extra.get("pos").and_then(Value::as_str).unwrap_or("");
        wtr.write_record([
            v.id.as_str(),
            v.term.as_str(),
            v.translation.as_str(),
            v.pronunciation.as_deref().unwrap_or(""),
            audio,
            &v.tags.join(", "),
            pos,
        ])
        .map_err(|e| CourseError::Csv(e.to_string()))?;
    }
    wtr.flush().map_err(|e| CourseError::Io {
        path: path.to_path_buf(),
        source: e,
    })
}

/// Header-driven vocab CSV import (UTF-8 BOM / UTF-8 / GBK).
/// Compatible with `tool/course_cli.py` exports (`id,term,translation,pronunciation,audioAsset,tags,pos`)
/// as well as legacy exports containing `level` or `|`-delimited tags.
pub fn import_vocab_csv(path: &Path) -> Result<Vec<VocabEntry>, CourseError> {
    let raw = fs::read(path).map_err(|source| CourseError::Io {
        path: path.to_path_buf(),
        source,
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
    let i_term = col(&["term", "word"]);
    let i_trans = col(&["translation", "meaning"]);
    let i_pron = col(&["pronunciation"]);
    let i_audio = col(&["audioAsset", "audio_asset", "audio"]);
    let i_tags = col(&["tags"]);
    let i_pos = col(&["pos"]);
    let i_level = col(&["level"]);

    if i_term.is_none() && i_id.is_none() {
        return Err(CourseError::Csv("CSV 缺少必需列 `id` 或 `term`".to_string()));
    }

    let mut entries = Vec::new();
    for (row_idx, rec) in rdr.records().enumerate() {
        let rec = rec.map_err(|e| CourseError::Csv(e.to_string()))?;
        let get = |idx: Option<usize>| -> String {
            idx.and_then(|i| rec.get(i))
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let id = get(i_id);
        let term = get(i_term);
        let translation = get(i_trans);
        if term.is_empty() && id.is_empty() {
            continue;
        }
        if id.is_empty() && term.is_empty() {
            return Err(CourseError::Csv(format!("第 {} 行词汇 term 不能为空", row_idx + 2)));
        }
        let pron = get(i_pron);
        let audio = get(i_audio);
        let tags_raw = get(i_tags);
        let pos = get(i_pos);
        let level = get(i_level);
        if !level.is_empty() && !crate::pedagogy::is_valid_cefr_level(&level) {
            return Err(CourseError::Csv(format!(
                "第 {} 行词汇 level「{level}」不是有效 CEFR 等级",
                row_idx + 2
            )));
        }
        let parsed_tags = parse_csv_tags(&tags_raw);

        let mut extra = BTreeMap::new();
        if !audio.is_empty() {
            extra.insert("audioAsset".to_string(), Value::String(audio));
        }
        if !pos.is_empty() {
            extra.insert("pos".to_string(), Value::String(pos));
        }

        entries.push(VocabEntry {
            id: if id.is_empty() {
                CourseBundle::next_short_id("w")
            } else {
                id
            },
            term,
            translation,
            pronunciation: if pron.is_empty() { None } else { Some(pron) },
            level: if level.is_empty() { None } else { Some(level) },
            tags: parsed_tags,
            extra,
        });
    }
    Ok(entries)
}

/// Merge imported vocab rows into `existing` while preserving untouched `extra` keys
/// (such as `introducedInLessonId`, `learningGoal`). Empty optional fields in imported CSV rows
/// clear those optional fields on matching entries.
pub fn merge_vocab_csv_rows(
    existing: &[VocabEntry],
    incoming: Vec<VocabEntry>,
    replace: bool,
) -> (Vec<VocabEntry>, usize) {
    if replace {
        let count = incoming.len();
        return (incoming, count);
    }
    let mut merged = existing.to_vec();
    let mut idx_by_id: HashMap<String, usize> = merged
        .iter()
        .enumerate()
        .map(|(i, v)| (v.id.clone(), i))
        .collect();
    let mut touched = 0usize;
    for row in incoming {
        if let Some(&pos) = idx_by_id.get(&row.id) {
            let ex = &mut merged[pos];
            if !row.term.is_empty() {
                ex.term = row.term;
            }
            if !row.translation.is_empty() {
                ex.translation = row.translation;
            }
            ex.pronunciation = row.pronunciation;
            ex.level = row.level;
            ex.tags = row.tags;
            for key in ["audioAsset", "pos"] {
                if let Some(val) = row.extra.get(key) {
                    ex.extra.insert(key.to_string(), val.clone());
                } else {
                    ex.extra.remove(key);
                }
            }
            for (k, v) in row.extra {
                ex.extra.insert(k, v);
            }
        } else {
            idx_by_id.insert(row.id.clone(), merged.len());
            merged.push(row);
        }
        touched += 1;
    }
    (merged, touched)
}
