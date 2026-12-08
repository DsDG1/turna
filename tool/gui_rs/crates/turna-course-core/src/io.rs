//! Course JSON IO, shell projection, atomic staging, backup, and CSV exchange.
//!
//! Mirrors `tool/gui/src/backend/course_io.py` and resource CSV helpers.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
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
}

#[derive(Serialize, Deserialize)]
struct ExpressionsFile {
    #[serde(default = "default_one")]
    version: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    language: String,
    #[serde(default)]
    expressions: Vec<ExpressionEntry>,
}

#[derive(Serialize, Deserialize)]
struct GrammarPointsFile {
    #[serde(default = "default_one")]
    version: u32,
    #[serde(rename = "grammarPoints", default)]
    grammar_points: Vec<GrammarPoint>,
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
    // Strip UTF-8 BOM if present.
    let trimmed = text.strip_prefix('\u{feff}').unwrap_or(&text);
    serde_json::from_str(trimmed).map_err(|source| CourseError::JsonParse {
        path: path.to_path_buf(),
        source,
    })
}

fn write_json_pretty<T: Serialize>(path: &Path, value: &T) -> Result<(), CourseError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| CourseError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    fs::write(path, text).map_err(|source| CourseError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// Mirror `project_section_shells` in `course_io.py`:
/// copy section body fields onto `index.sections` shells without wiping
/// `level` when omitted on the body.
pub fn project_section_shells(index: &mut CourseIndex, sections: &[Section]) {
    for shell in &mut index.sections {
        if let Some(body) = sections.iter().find(|s| s.id == shell.id) {
            shell.name = body.name.clone();
            shell.description = body.description.clone();
            if let Some(prereqs) = &body.prerequisite_section_ids {
                shell.prerequisite_section_ids = Some(prereqs.clone());
            }
            if let Some(level) = &body.level {
                shell.level = Some(level.clone());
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
        let section: Section = read_json(&sec_path)?;
        sections.push(section);
    }

    let vocab_path = course_dir.join("vocab.json");
    let vocab = if vocab_path.is_file() {
        let vf: VocabFile = read_json(&vocab_path)?;
        vf.words
    } else {
        Vec::new()
    };

    let expr_path = course_dir.join("expressions.json");
    let (expressions, expressions_version) = if expr_path.is_file() {
        let ef: ExpressionsFile = read_json(&expr_path)?;
        (ef.expressions, ef.version)
    } else {
        (Vec::new(), 1)
    };

    let gp_path = course_dir.join("grammar_points.json");
    let grammar_points = if gp_path.is_file() {
        let gf: GrammarPointsFile = read_json(&gp_path)?;
        gf.grammar_points
    } else {
        Vec::new()
    };

    Ok(CourseBundle {
        index,
        sections,
        vocab,
        expressions,
        grammar_points,
        expressions_version,
    })
}

pub fn write_files_to_dir(bundle: &CourseBundle, target_dir: &Path) -> Result<(), CourseError> {
    fs::create_dir_all(target_dir.join("sections")).map_err(|source| CourseError::Io {
        path: target_dir.join("sections"),
        source,
    })?;

    let mut index_copy = bundle.index.clone();
    project_section_shells(&mut index_copy, &bundle.sections);

    write_json_pretty(&target_dir.join("index.json"), &index_copy)?;

    for section in &bundle.sections {
        let rel = bundle
            .section_file_rel(&section.id)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(format!("sections/{}.json", section.id)));
        write_json_pretty(&target_dir.join(rel), section)?;
    }

    let language = index_copy.language.clone();
    write_json_pretty(
        &target_dir.join("vocab.json"),
        &VocabFile {
            version: 1,
            language: language.clone(),
            words: bundle.vocab.clone(),
        },
    )?;
    write_json_pretty(
        &target_dir.join("expressions.json"),
        &ExpressionsFile {
            version: bundle.expressions_version,
            language,
            expressions: bundle.expressions.clone(),
        },
    )?;
    write_json_pretty(
        &target_dir.join("grammar_points.json"),
        &GrammarPointsFile {
            version: 1,
            grammar_points: bundle.grammar_points.clone(),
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
            // On Windows fs::rename replaces existing files on the same volume,
            // fallback to copy+remove if across volumes.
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

pub fn export_vocab_csv(vocab: &[VocabEntry], path: &Path) -> Result<(), CourseError> {
    let mut wtr = csv::Writer::from_path(path).map_err(|e| CourseError::Csv(e.to_string()))?;
    wtr.write_record(["id", "term", "translation", "pronunciation", "level", "tags"])
        .map_err(|e| CourseError::Csv(e.to_string()))?;
    for v in vocab {
        wtr.write_record([
            v.id.as_str(),
            v.term.as_str(),
            v.translation.as_str(),
            v.pronunciation.as_deref().unwrap_or(""),
            v.level.as_deref().unwrap_or(""),
            &v.tags.join("|"),
        ])
        .map_err(|e| CourseError::Csv(e.to_string()))?;
    }
    wtr.flush().map_err(|e| CourseError::Csv(e.to_string()))
}

pub fn import_vocab_csv(path: &Path) -> Result<Vec<VocabEntry>, CourseError> {
    let raw = fs::read(path).map_err(|source| CourseError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let text = decode_utf8_or_gbk(&raw)?;
    let mut rdr = csv::Reader::from_reader(text.as_bytes());
    let mut entries = Vec::new();
    for rec in rdr.records() {
        let rec = rec.map_err(|e| CourseError::Csv(e.to_string()))?;
        let id = rec.get(0).unwrap_or("").trim().to_string();
        let term = rec.get(1).unwrap_or("").trim().to_string();
        let translation = rec.get(2).unwrap_or("").trim().to_string();
        let pron = rec.get(3).unwrap_or("").trim();
        let level = rec.get(4).unwrap_or("").trim();
        let tags_raw = rec.get(5).unwrap_or("").trim();
        if term.is_empty() && id.is_empty() {
            continue;
        }
        entries.push(VocabEntry {
            id: if id.is_empty() {
                CourseBundle::next_short_id("w")
            } else {
                id
            },
            term,
            translation,
            pronunciation: if pron.is_empty() {
                None
            } else {
                Some(pron.to_string())
            },
            level: if level.is_empty() {
                None
            } else {
                Some(level.to_string())
            },
            tags: if tags_raw.is_empty() {
                Vec::new()
            } else {
                tags_raw
                    .split('|')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            },
            extra: Default::default(),
        });
    }
    Ok(entries)
}
