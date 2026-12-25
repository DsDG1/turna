//! Course JSON IO, shell projection, crash-durable atomic staging, backup, and CSV exchange.
//!
//! Mirrors the retired Python editor and `tool/course_cli.py` CSV exchange.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::model::{CourseBundle, CourseIndex, ExpressionEntry, GrammarPoint, Section, VocabEntry};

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

#[derive(Serialize)]
struct VocabFileRef<'a> {
    version: u32,
    #[serde(skip_serializing_if = "str::is_empty")]
    language: &'a str,
    words: &'a [VocabEntry],
    #[serde(flatten)]
    extra: &'a BTreeMap<String, Value>,
}

#[derive(Serialize)]
struct ExpressionsFileRef<'a> {
    version: u32,
    #[serde(skip_serializing_if = "str::is_empty")]
    language: &'a str,
    expressions: &'a [ExpressionEntry],
    #[serde(flatten)]
    extra: &'a BTreeMap<String, Value>,
}

#[derive(Serialize)]
struct GrammarPointsFileRef<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<u32>,
    #[serde(rename = "grammarPoints")]
    grammar_points: &'a [GrammarPoint],
    #[serde(flatten)]
    extra: &'a BTreeMap<String, Value>,
}

fn default_one() -> u32 {
    1
}

pub fn is_course_dir(path: &Path) -> bool {
    path.join("index.json").is_file()
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, CourseError> {
    let bytes = fs::read(path).map_err(|source| CourseError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
    serde_json::from_slice(slice).map_err(|source| CourseError::JsonParse {
        path: path.to_path_buf(),
        source,
    })
}

/// Crash-durable atomic JSON write: sibling `.tmp` → flush + `sync_all()` → `rename`.
/// Mirrors `tool/course_cli.py:save_json`.
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), CourseError> {
    write_json_impl(path, value, true, true)
}

fn write_json_impl<T: Serialize>(
    path: &Path,
    value: &T,
    sync_to_disk: bool,
    ensure_parent_dir: bool,
) -> Result<(), CourseError> {
    if ensure_parent_dir {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| CourseError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
    }

    if !sync_to_disk {
        let f = fs::File::create(path).map_err(|source| CourseError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let mut w = BufWriter::with_capacity(64 * 1024, f);
        serde_json::to_writer_pretty(&mut w, value)?;
        w.write_all(b"\n").map_err(|source| CourseError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        w.flush().map_err(|source| CourseError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        return Ok(());
    }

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
        let f = fs::File::create(&tmp_path).map_err(|source| CourseError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        let mut w = BufWriter::with_capacity(64 * 1024, f);
        serde_json::to_writer_pretty(&mut w, value)?;
        w.write_all(b"\n").map_err(|source| CourseError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        let f = w.into_inner().map_err(|e| CourseError::Io {
            path: tmp_path.clone(),
            source: e.into_error(),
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
    let by_id: HashMap<&str, &Section> = sections.iter().map(|s| (s.id.as_str(), s)).collect();
    for shell in &mut index.sections {
        if let Some(body) = by_id.get(shell.id.as_str()) {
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

fn shells_match_sections(index: &CourseIndex, sections: &[Section]) -> bool {
    let by_id: HashMap<&str, &Section> = sections.iter().map(|s| (s.id.as_str(), s)).collect();
    for shell in &index.sections {
        if let Some(body) = by_id.get(shell.id.as_str()) {
            if shell.name != body.name || shell.description != body.description {
                return false;
            }
            if let Some(prereqs) = &body.prerequisite_section_ids {
                if shell.prerequisite_section_ids.as_ref() != Some(prereqs) {
                    return false;
                }
            }
            match &body.level {
                Some(l) if !l.trim().is_empty() => {
                    if shell.level.as_deref() != Some(l.as_str()) {
                        return false;
                    }
                }
                Some(_) if shell.level.is_some() => return false,
                _ => {}
            }
        }
    }
    true
}

fn load_single_section(
    course_dir: &Path,
    shell: &crate::model::SectionShell,
) -> Result<Section, CourseError> {
    let sec_path = course_dir.join(&shell.file);
    let mut section: Section = read_json(&sec_path)?;
    // Preserve shell level / prerequisites if omitted in section body so projection doesn't strip them.
    if section.level.is_none() && shell.level.is_some() {
        section.level = shell.level.clone();
    }
    if section.prerequisite_section_ids.is_none() && shell.prerequisite_section_ids.is_some() {
        section.prerequisite_section_ids = shell.prerequisite_section_ids.clone();
    }
    Ok(section)
}

pub fn load_course(course_dir: &Path) -> Result<CourseBundle, CourseError> {
    if !is_course_dir(course_dir) {
        return Err(CourseError::InvalidCourseDir(format!(
            "缺少 index.json: {}",
            course_dir.display()
        )));
    }
    let index: CourseIndex = read_json(&course_dir.join("index.json"))?;

    let shells = index.sections.as_slice();
    let sec_count = shells.len();
    let next_idx = AtomicUsize::new(0);
    let next_idx_ref = &next_idx;

    type VocabLoadRes = Result<(Vec<VocabEntry>, u32, BTreeMap<String, Value>), CourseError>;
    type ExprLoadRes = Result<(Vec<ExpressionEntry>, u32, BTreeMap<String, Value>), CourseError>;
    type GrammarLoadRes =
        Result<(Vec<GrammarPoint>, Option<u32>, BTreeMap<String, Value>), CourseError>;

    let (sections_res, vocab_res, expr_res, gp_res) = std::thread::scope(|scope| {
        let vocab_handle = scope.spawn(|| -> VocabLoadRes {
            let vocab_path = course_dir.join("vocab.json");
            if vocab_path.is_file() {
                let vf: VocabFile = read_json(&vocab_path)?;
                Ok((vf.words, vf.version, vf.extra))
            } else {
                Ok((Vec::new(), 1, BTreeMap::new()))
            }
        });

        let expr_handle = scope.spawn(|| -> ExprLoadRes {
            let expr_path = course_dir.join("expressions.json");
            if expr_path.is_file() {
                let ef: ExpressionsFile = read_json(&expr_path)?;
                Ok((ef.expressions, ef.version, ef.extra))
            } else {
                Ok((Vec::new(), 1, BTreeMap::new()))
            }
        });

        let gp_handle = scope.spawn(|| -> GrammarLoadRes {
            let gp_path = course_dir.join("grammar_points.json");
            if gp_path.is_file() {
                let gf: GrammarPointsFile = read_json(&gp_path)?;
                Ok((gf.grammar_points, gf.version, gf.extra))
            } else {
                Ok((Vec::new(), Some(1), BTreeMap::new()))
            }
        });

        let sections_res: Result<Vec<Section>, CourseError> = if sec_count <= 1 {
            shells
                .iter()
                .map(|shell| load_single_section(course_dir, shell))
                .collect()
        } else {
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
                        local.push((i, load_single_section(course_dir, &shells[i])));
                    }
                    local
                }));
            }

            let mut slots: Vec<Option<Result<Section, CourseError>>> =
                (0..sec_count).map(|_| None).collect();
            loop {
                let i = next_idx_ref.fetch_add(1, Ordering::Relaxed);
                if i >= sec_count {
                    break;
                }
                slots[i] = Some(load_single_section(course_dir, &shells[i]));
            }
            for h in handles {
                for (i, res) in h.join().expect("section loader panicked") {
                    slots[i] = Some(res);
                }
            }
            let mut ordered = Vec::with_capacity(sec_count);
            let mut first_err = None;
            for slot in slots {
                match slot.expect("every section index processed") {
                    Ok(sec) => {
                        if first_err.is_none() {
                            ordered.push(sec);
                        }
                    }
                    Err(e) => {
                        if first_err.is_none() {
                            first_err = Some(e);
                        }
                    }
                }
            }
            match first_err {
                Some(e) => Err(e),
                None => Ok(ordered),
            }
        };

        (
            sections_res,
            vocab_handle.join().expect("vocab loader panicked"),
            expr_handle.join().expect("expressions loader panicked"),
            gp_handle.join().expect("grammar loader panicked"),
        )
    });

    let sections = sections_res?;
    let (vocab, vocab_version, vocab_extra) = vocab_res?;
    let (expressions, expressions_version, expressions_extra) = expr_res?;
    let (grammar_points, grammar_version, grammar_extra) = gp_res?;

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

/// Deep-clone a `CourseBundle` in parallel across CPU cores when it has `>= 2` sections,
/// preserving exact section ordering while concurrently cloning index and resource tables.
pub fn clone_bundle_parallel(bundle: &CourseBundle) -> CourseBundle {
    let sec_count = bundle.sections.len();
    if sec_count < 2 {
        return bundle.clone();
    }

    let sections_slice = bundle.sections.as_slice();
    let next_idx = AtomicUsize::new(0);
    let next_idx_ref = &next_idx;

    let (
        sections,
        (index, vocab, expressions, grammar_points, vocab_extra, expressions_extra, grammar_extra),
    ) = std::thread::scope(|scope| {
        let meta_handle = scope.spawn(|| {
            (
                bundle.index.clone(),
                bundle.vocab.clone(),
                bundle.expressions.clone(),
                bundle.grammar_points.clone(),
                bundle.vocab_extra.clone(),
                bundle.expressions_extra.clone(),
                bundle.grammar_extra.clone(),
            )
        });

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
                    local.push((i, sections_slice[i].clone()));
                }
                local
            }));
        }

        let mut slots: Vec<Option<Section>> = (0..sec_count).map(|_| None).collect();
        loop {
            let i = next_idx_ref.fetch_add(1, Ordering::Relaxed);
            if i >= sec_count {
                break;
            }
            slots[i] = Some(sections_slice[i].clone());
        }
        for h in handles {
            for (i, sec) in h.join().expect("section cloner panicked") {
                slots[i] = Some(sec);
            }
        }
        let sections: Vec<Section> = slots
            .into_iter()
            .map(|s| s.expect("every section index cloned"))
            .collect();
        let meta = meta_handle.join().expect("bundle metadata cloner panicked");
        (sections, meta)
    });

    CourseBundle {
        index,
        sections,
        vocab,
        expressions,
        grammar_points,
        vocab_version: bundle.vocab_version,
        expressions_version: bundle.expressions_version,
        grammar_version: bundle.grammar_version,
        vocab_extra,
        expressions_extra,
        grammar_extra,
    }
}

pub fn write_files_to_dir(bundle: &CourseBundle, target_dir: &Path) -> Result<(), CourseError> {
    write_files_to_dir_impl(bundle, target_dir, true)
}

/// Fast staged write for ephemeral temp directories (skips per-file `sync_all` & `.tmp` double-rename
/// since the entire staging dir is atomically swapped into place afterwards).
pub fn write_files_to_dir_fast(
    bundle: &CourseBundle,
    target_dir: &Path,
) -> Result<(), CourseError> {
    write_files_to_dir_impl(bundle, target_dir, false)
}

fn write_files_to_dir_impl(
    bundle: &CourseBundle,
    target_dir: &Path,
    atomic_sync: bool,
) -> Result<(), CourseError> {
    let sections_dir = target_dir.join("sections");
    fs::create_dir_all(&sections_dir).map_err(|source| CourseError::Io {
        path: sections_dir,
        source,
    })?;

    let index_ref: Cow<'_, CourseIndex> = if shells_match_sections(&bundle.index, &bundle.sections)
    {
        Cow::Borrowed(&bundle.index)
    } else {
        let mut index_copy = bundle.index.clone();
        project_section_shells(&mut index_copy, &bundle.sections);
        Cow::Owned(index_copy)
    };
    let file_by_id: HashMap<&str, &str> = index_ref
        .sections
        .iter()
        .map(|s| (s.id.as_str(), s.file.as_str()))
        .collect();

    write_json_impl(
        &target_dir.join("index.json"),
        index_ref.as_ref(),
        atomic_sync,
        false,
    )?;

    for section in &bundle.sections {
        let rel = file_by_id
            .get(section.id.as_str())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(format!("sections/{}.json", section.id)));
        let needs_mkdir = rel.parent() != Some(Path::new("sections"));
        write_json_impl(&target_dir.join(&rel), section, atomic_sync, needs_mkdir)?;
    }

    let language = index_ref.language.as_str();
    let vocab_ref = VocabFileRef {
        version: bundle.vocab_version.max(1),
        language,
        words: &bundle.vocab,
        extra: &bundle.vocab_extra,
    };
    let expr_ref = ExpressionsFileRef {
        version: bundle.expressions_version.max(1),
        language,
        expressions: &bundle.expressions,
        extra: &bundle.expressions_extra,
    };
    let gp_ref = GrammarPointsFileRef {
        version: bundle.grammar_version,
        grammar_points: &bundle.grammar_points,
        extra: &bundle.grammar_extra,
    };
    write_json_impl(
        &target_dir.join("vocab.json"),
        &vocab_ref,
        atomic_sync,
        false,
    )?;
    write_json_impl(
        &target_dir.join("expressions.json"),
        &expr_ref,
        atomic_sync,
        false,
    )?;
    write_json_impl(
        &target_dir.join("grammar_points.json"),
        &gp_ref,
        atomic_sync,
        false,
    )?;

    Ok(())
}

/// Plan describing which course JSON files actually changed compared to the last saved snapshot.
#[derive(Debug, Default, Clone)]
pub struct CourseDirtyPlan {
    pub index_changed: bool,
    pub vocab_changed: bool,
    pub expressions_changed: bool,
    pub grammar_changed: bool,
    pub changed_sections: Vec<(usize, PathBuf)>,
    pub removed_files: Vec<PathBuf>,
}

impl CourseDirtyPlan {
    pub fn is_empty(&self) -> bool {
        !self.index_changed
            && !self.vocab_changed
            && !self.expressions_changed
            && !self.grammar_changed
            && self.changed_sections.is_empty()
            && self.removed_files.is_empty()
    }

    pub fn backup_rel_paths(&self) -> Vec<PathBuf> {
        let mut out =
            Vec::with_capacity(4 + self.changed_sections.len() + self.removed_files.len());
        if self.index_changed {
            out.push(PathBuf::from("index.json"));
        }
        if self.vocab_changed {
            out.push(PathBuf::from("vocab.json"));
        }
        if self.expressions_changed {
            out.push(PathBuf::from("expressions.json"));
        }
        if self.grammar_changed {
            out.push(PathBuf::from("grammar_points.json"));
        }
        for (_, rel) in &self.changed_sections {
            out.push(rel.clone());
        }
        for rel in &self.removed_files {
            if !out.contains(rel) {
                out.push(rel.clone());
            }
        }
        out
    }
}

/// Compute which course JSON files differ between `saved` and `current` (or are missing on disk).
/// Expects `current.index` shells to already be projected from `current.sections`.
pub fn compute_dirty_files(
    saved: &CourseBundle,
    current: &CourseBundle,
    course_dir: &Path,
) -> CourseDirtyPlan {
    let lang_changed = current.index.language != saved.index.language;
    let index_changed = current.index != saved.index || !course_dir.join("index.json").is_file();
    let vocab_changed = lang_changed
        || current.vocab != saved.vocab
        || current.vocab_version != saved.vocab_version
        || current.vocab_extra != saved.vocab_extra
        || !course_dir.join("vocab.json").is_file();
    let expressions_changed = lang_changed
        || current.expressions != saved.expressions
        || current.expressions_version != saved.expressions_version
        || current.expressions_extra != saved.expressions_extra
        || !course_dir.join("expressions.json").is_file();
    let grammar_changed = current.grammar_points != saved.grammar_points
        || current.grammar_version != saved.grammar_version
        || current.grammar_extra != saved.grammar_extra
        || !course_dir.join("grammar_points.json").is_file();

    let saved_by_id: HashMap<&str, &Section> =
        saved.sections.iter().map(|s| (s.id.as_str(), s)).collect();
    let saved_file_by_id: HashMap<&str, &str> = saved
        .index
        .sections
        .iter()
        .map(|s| (s.id.as_str(), s.file.as_str()))
        .collect();
    let cur_file_by_id: HashMap<&str, &str> = current
        .index
        .sections
        .iter()
        .map(|s| (s.id.as_str(), s.file.as_str()))
        .collect();

    let mut changed_sections = Vec::new();
    let mut keep_rel: HashSet<PathBuf> = HashSet::with_capacity(current.sections.len());

    for (idx, sec) in current.sections.iter().enumerate() {
        let rel_str = cur_file_by_id.get(sec.id.as_str()).copied();
        let rel = rel_str
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(format!("sections/{}.json", sec.id)));
        let sec_changed = match saved_by_id.get(sec.id.as_str()) {
            None => true,
            Some(old) => {
                *old != sec
                    || saved_file_by_id.get(sec.id.as_str()).copied()
                        != Some(rel.to_string_lossy().as_ref())
                    || !course_dir.join(&rel).is_file()
            }
        };
        if sec_changed {
            changed_sections.push((idx, rel.clone()));
        }
        keep_rel.insert(rel);
    }

    let mut removed_files = Vec::new();
    let sections_dir = course_dir.join("sections");
    if let Ok(entries) = fs::read_dir(&sections_dir) {
        for entry in entries.flatten() {
            let is_file = entry.file_type().map(|ft| ft.is_file()).unwrap_or(false);
            if !is_file {
                continue;
            }
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                if let Ok(rel) = path.strip_prefix(course_dir) {
                    if !keep_rel.contains(rel) {
                        removed_files.push(rel.to_path_buf());
                    }
                }
            }
        }
    }

    CourseDirtyPlan {
        index_changed,
        vocab_changed,
        expressions_changed,
        grammar_changed,
        changed_sections,
        removed_files,
    }
}

enum DirtyWriteJob<'a> {
    Index,
    Section(usize, &'a Path),
    Vocab,
    Expressions,
    Grammar,
}

fn run_dirty_write_job(
    job: &DirtyWriteJob<'_>,
    bundle: &CourseBundle,
    target_dir: &Path,
) -> Result<(), CourseError> {
    let language = bundle.index.language.as_str();
    match job {
        DirtyWriteJob::Index => {
            write_json_impl(&target_dir.join("index.json"), &bundle.index, false, false)
        }
        DirtyWriteJob::Section(sec_idx, rel) => {
            if let Some(section) = bundle.sections.get(*sec_idx) {
                write_json_impl(&target_dir.join(rel), section, false, false)
            } else {
                Ok(())
            }
        }
        DirtyWriteJob::Vocab => {
            let vocab_ref = VocabFileRef {
                version: bundle.vocab_version.max(1),
                language,
                words: &bundle.vocab,
                extra: &bundle.vocab_extra,
            };
            write_json_impl(&target_dir.join("vocab.json"), &vocab_ref, false, false)
        }
        DirtyWriteJob::Expressions => {
            let expr_ref = ExpressionsFileRef {
                version: bundle.expressions_version.max(1),
                language,
                expressions: &bundle.expressions,
                extra: &bundle.expressions_extra,
            };
            write_json_impl(
                &target_dir.join("expressions.json"),
                &expr_ref,
                false,
                false,
            )
        }
        DirtyWriteJob::Grammar => {
            let gp_ref = GrammarPointsFileRef {
                version: bundle.grammar_version,
                grammar_points: &bundle.grammar_points,
                extra: &bundle.grammar_extra,
            };
            write_json_impl(
                &target_dir.join("grammar_points.json"),
                &gp_ref,
                false,
                false,
            )
        }
    }
}

/// Fast staged write of ONLY the changed course JSON files into `target_dir`.
/// Expects `bundle.index` shells to already be projected.
pub fn write_changed_files_to_dir_fast(
    bundle: &CourseBundle,
    plan: &CourseDirtyPlan,
    target_dir: &Path,
) -> Result<(), CourseError> {
    if !plan.changed_sections.is_empty() {
        let sections_dir = target_dir.join("sections");
        fs::create_dir_all(&sections_dir).map_err(|source| CourseError::Io {
            path: sections_dir,
            source,
        })?;
        for (_, rel) in &plan.changed_sections {
            if rel.parent() != Some(Path::new("sections")) {
                if let Some(parent) = target_dir.join(rel).parent() {
                    fs::create_dir_all(parent).map_err(|source| CourseError::Io {
                        path: parent.to_path_buf(),
                        source,
                    })?;
                }
            }
        }
    } else if plan.index_changed
        || plan.vocab_changed
        || plan.expressions_changed
        || plan.grammar_changed
    {
        fs::create_dir_all(target_dir).map_err(|source| CourseError::Io {
            path: target_dir.to_path_buf(),
            source,
        })?;
    }

    let mut jobs: Vec<DirtyWriteJob<'_>> = Vec::with_capacity(4 + plan.changed_sections.len());
    if plan.index_changed {
        jobs.push(DirtyWriteJob::Index);
    }
    for (sec_idx, rel) in &plan.changed_sections {
        if bundle.sections.get(*sec_idx).is_some() {
            jobs.push(DirtyWriteJob::Section(*sec_idx, rel.as_path()));
        }
    }
    if plan.vocab_changed {
        jobs.push(DirtyWriteJob::Vocab);
    }
    if plan.expressions_changed {
        jobs.push(DirtyWriteJob::Expressions);
    }
    if plan.grammar_changed {
        jobs.push(DirtyWriteJob::Grammar);
    }

    if jobs.is_empty() {
        return Ok(());
    }
    if jobs.len() == 1 {
        return run_dirty_write_job(&jobs[0], bundle, target_dir);
    }

    let job_count = jobs.len();
    let jobs_slice = jobs.as_slice();
    let next_idx = AtomicUsize::new(0);
    let next_idx_ref = &next_idx;

    let slots = std::thread::scope(|scope| {
        let worker_count = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(2, 8)
            .min(job_count);

        let mut handles = Vec::with_capacity(worker_count - 1);
        for _ in 0..(worker_count - 1) {
            handles.push(scope.spawn(move || {
                let mut local = Vec::new();
                loop {
                    let i = next_idx_ref.fetch_add(1, Ordering::Relaxed);
                    if i >= job_count {
                        break;
                    }
                    local.push((i, run_dirty_write_job(&jobs_slice[i], bundle, target_dir)));
                }
                local
            }));
        }

        let mut slots: Vec<Option<Result<(), CourseError>>> =
            (0..job_count).map(|_| None).collect();
        loop {
            let i = next_idx_ref.fetch_add(1, Ordering::Relaxed);
            if i >= job_count {
                break;
            }
            slots[i] = Some(run_dirty_write_job(&jobs_slice[i], bundle, target_dir));
        }
        for h in handles {
            for (i, res) in h.join().expect("dirty file writer panicked") {
                slots[i] = Some(res);
            }
        }
        slots
    });

    for slot in slots {
        slot.expect("every write job processed")?;
    }
    Ok(())
}

/// Copy ONLY the known course JSON files (`index.json`, `vocab.json`, `expressions.json`,
/// `grammar_points.json`, and `sections/*.json`) under `src` into `dst`, then prune old backups.
/// Never descends into `media/` or arbitrary subdirectories.
pub fn backup_json_files(src: &Path, dst: &Path, keep: usize) -> Result<(), CourseError> {
    const ROOT_FILES: &[&str] = &[
        "index.json",
        "vocab.json",
        "expressions.json",
        "grammar_points.json",
    ];
    let mut created_dst = false;
    for name in ROOT_FILES {
        let path = src.join(name);
        if path.is_file() {
            if !created_dst {
                fs::create_dir_all(dst).map_err(|source| CourseError::Io {
                    path: dst.to_path_buf(),
                    source,
                })?;
                created_dst = true;
            }
            let target = dst.join(name);
            fs::copy(&path, &target).map_err(|source| CourseError::Io {
                path: target,
                source,
            })?;
        }
    }

    let src_sections = src.join("sections");
    if let Ok(entries) = fs::read_dir(&src_sections) {
        let dst_sections = dst.join("sections");
        let mut created_sections = false;
        for entry in entries {
            let entry = entry.map_err(|source| CourseError::Io {
                path: src_sections.clone(),
                source,
            })?;
            let is_file = entry.file_type().map(|ft| ft.is_file()).unwrap_or(false);
            if !is_file {
                continue;
            }
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                if !created_sections {
                    fs::create_dir_all(&dst_sections).map_err(|source| CourseError::Io {
                        path: dst_sections.clone(),
                        source,
                    })?;
                    created_sections = true;
                }
                let target = dst_sections.join(&name);
                fs::copy(&path, &target).map_err(|source| CourseError::Io {
                    path: target,
                    source,
                })?;
            }
        }
    }

    if let Some(backup_root) = dst.parent() {
        prune_old_backups(backup_root, keep);
    }
    Ok(())
}

/// Copy only the specified relative course JSON paths that currently exist in `src` into `dst`,
/// then prune old backups.
pub fn backup_selected_json_files(
    src: &Path,
    dst: &Path,
    rel_paths: &[PathBuf],
    keep: usize,
) -> Result<(), CourseError> {
    let mut created_dst = false;
    let mut created_sections = false;
    let mut copied_any = false;
    for rel in rel_paths {
        let src_path = src.join(rel);
        if !src_path.is_file() {
            continue;
        }
        let target = dst.join(rel);
        if rel.parent() == Some(Path::new("sections")) {
            if !created_sections {
                let dst_sections = dst.join("sections");
                fs::create_dir_all(&dst_sections).map_err(|source| CourseError::Io {
                    path: dst_sections,
                    source,
                })?;
                created_sections = true;
                created_dst = true;
            }
        } else if rel.parent().is_none_or(|p| p.as_os_str().is_empty()) {
            if !created_dst {
                fs::create_dir_all(dst).map_err(|source| CourseError::Io {
                    path: dst.to_path_buf(),
                    source,
                })?;
                created_dst = true;
            }
        } else if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|source| CourseError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        fs::copy(&src_path, &target).map_err(|source| CourseError::Io {
            path: target,
            source,
        })?;
        copied_any = true;
    }
    if copied_any {
        if let Some(backup_root) = dst.parent() {
            prune_old_backups(backup_root, keep);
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
        .filter(|e| {
            e.file_type().map(|ft| ft.is_dir()).unwrap_or(false)
                && !e.file_name().to_string_lossy().starts_with('.')
        })
        .map(|e| e.path())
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
    if let Ok(entries) = fs::read_dir(&sections_dir) {
        for entry in entries.flatten() {
            if !entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                continue;
            }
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
    Ok(())
}

/// Atomically swap ONLY staged changed `.json` files from `tmp_dir` into `course_dir`
/// and remove explicitly deleted section files in `removed_files`.
pub fn replace_changed_course_files(
    tmp_dir: &Path,
    course_dir: &Path,
    removed_files: &[PathBuf],
) -> Result<(), CourseError> {
    let mut written_rel = BTreeSet::new();
    move_json_recursive(tmp_dir, tmp_dir, course_dir, &mut written_rel)?;
    for rel in removed_files {
        let target = course_dir.join(rel);
        let _ = fs::remove_file(&target);
    }
    Ok(())
}

/// Best-effort repair if swapping into `course_dir` fails mid-flight (mirrors `course_io.py:_repair_course_dir_after_failure`).
pub fn repair_course_dir_from_snapshot(
    snapshot: &CourseBundle,
    course_dir: &Path,
) -> Result<(), CourseError> {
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
    let mut ensured_dir = false;
    for entry in entries {
        let entry = entry.map_err(|source| CourseError::Io {
            path: current.to_path_buf(),
            source,
        })?;
        let ft = entry.file_type().map_err(|source| CourseError::Io {
            path: entry.path(),
            source,
        })?;
        let path = entry.path();
        if ft.is_dir() {
            move_json_recursive(tmp_root, &path, course_dir, written_rel)?;
        } else if ft.is_file() && path.extension().and_then(|e| e.to_str()) == Some("json") {
            let rel = path.strip_prefix(tmp_root).unwrap_or(&path).to_path_buf();
            let target = course_dir.join(&rel);
            if !ensured_dir {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|source| CourseError::Io {
                        path: parent.to_path_buf(),
                        source,
                    })?;
                }
                ensured_dir = true;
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
        return Err(CourseError::Csv(
            "CSV 缺少必需列 `id` 或 `term`".to_string(),
        ));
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
            return Err(CourseError::Csv(format!(
                "第 {} 行词汇 term 不能为空",
                row_idx + 2
            )));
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
                if !row.extra.contains_key(key) {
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
