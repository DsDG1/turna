//! Safe course media picker, copy service, and unified asset path resolution.
//!
//! Mirrors `retired-python-gui/src/backend/course_media.py`, `application/media_service.py`,
//! and `tool/course_cli.py` audio/media resolution.

use std::path::{Component, Path, PathBuf};

pub const ALLOWED_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "svg"];
pub const ALLOWED_AUDIO_EXTENSIONS: &[&str] = &["mp3", "ogg", "wav", "m4a", "aac", "opus"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Audio,
    Any,
}

impl MediaKind {
    pub fn allowed_extensions(self) -> Vec<&'static str> {
        match self {
            MediaKind::Image => ALLOWED_IMAGE_EXTENSIONS.to_vec(),
            MediaKind::Audio => ALLOWED_AUDIO_EXTENSIONS.to_vec(),
            MediaKind::Any => {
                let mut v = ALLOWED_IMAGE_EXTENSIONS.to_vec();
                v.extend_from_slice(ALLOWED_AUDIO_EXTENSIONS);
                v
            }
        }
    }
}

/// Map a course language code (e.g. `tr`, `tr-TR`, `fr`) to the canonical `assets/sounds/<dir>` name.
/// Mirrors `tool/course_cli.py:sound_directory_for_language` (only `tr` maps to `turkish`; other
/// ISO base codes are preserved verbatim).
pub fn language_sound_dir(language: &str) -> String {
    let base = language
        .trim()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match base.as_str() {
        "tr" | "turkish" | "" => "turkish".to_string(),
        other => other.to_string(),
    }
}

/// Returns true if `value` is a sanctioned internal media URI (`anki://` or `turnapack://`).
pub fn is_internal_media_uri(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.starts_with("anki://") || trimmed.starts_with("turnapack://")
}

/// Reject unsafe relative media values (path traversal, absolute paths, external URL schemes).
/// Allows `anki://` and `turnapack://` internal protocol references (matching `course_media.py`).
pub fn reject_unsafe_media_value(value: &str) -> Result<(), String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || is_internal_media_uri(trimmed) {
        return Ok(());
    }
    if trimmed.contains("://")
        || trimmed.contains(':')
        || trimmed.starts_with('/')
        || trimmed.starts_with('\\')
    {
        return Err(format!("不允许使用绝对路径、盘符或外部/脚本协议：{trimmed}"));
    }
    for comp in Path::new(trimmed).components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err(format!("媒体路径包含越界片段：{trimmed}"));
        }
    }
    Ok(())
}

/// Sanitize a filename to safe characters while keeping the lowercase extension.
pub fn safe_filename(raw: &str) -> String {
    let path = Path::new(raw);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let mut clean_stem = String::new();
    for ch in stem.chars() {
        if ch.is_alphanumeric() || ch == '-' || ch == '_' {
            clean_stem.push(ch);
        } else if (ch.is_whitespace() || ch == '.') && !clean_stem.ends_with('_') {
            clean_stem.push('_');
        }
    }
    let clean_stem = clean_stem.trim_matches('_');
    let clean_stem = if clean_stem.is_empty() {
        "file"
    } else {
        clean_stem
    };
    if ext.is_empty() {
        clean_stem.to_string()
    } else {
        format!("{clean_stem}.{ext}")
    }
}

fn file_matches_bytes(path: &Path, expected: &[u8]) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() == expected.len() as u64)
        && std::fs::read(path).is_ok_and(|existing| existing == expected)
}

/// Copy an external file safely into `<course_dir>/media/[subdir/]<safe_name>`.
/// Deduplicates byte-identical files and uses deterministic `-2..-999` collision suffixes.
/// Returns the course-relative forward-slash path (e.g. `media/images/cat.png`).
pub fn copy_into_course_media(
    course_dir: &Path,
    source: &Path,
    kind: MediaKind,
    subdir: Option<&str>,
) -> Result<String, String> {
    if !source.is_file() {
        return Err(format!("源文件不存在：{}", source.display()));
    }
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let allowed = kind.allowed_extensions();
    if !allowed.iter().any(|a| *a == ext) {
        return Err(format!(
            "不支持的媒体格式 `.{ext}`，允许：{}",
            allowed.join(", ")
        ));
    }

    // If source is already inside `<course_dir>/media`, return its relative path directly.
    if let (Ok(canon_src), Ok(canon_course)) = (source.canonicalize(), course_dir.canonicalize()) {
        if let Ok(rel) = canon_src.strip_prefix(&canon_course) {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if rel_str.starts_with("media/") {
                reject_unsafe_media_value(&rel_str)?;
                return Ok(rel_str);
            }
        }
    }

    let mut dest_dir = course_dir.join("media");
    if let Some(sub) = subdir.map(str::trim).filter(|s| !s.is_empty()) {
        reject_unsafe_media_value(sub)?;
        dest_dir = dest_dir.join(sub);
    }
    std::fs::create_dir_all(&dest_dir)
        .map_err(|e| format!("创建媒体目录失败：{} ({e})", dest_dir.display()))?;

    let raw_name = source
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let base_name = safe_filename(raw_name);
    let src_bytes = std::fs::read(source)
        .map_err(|e| format!("读取源文件失败：{} ({e})", source.display()))?;

    let stem = Path::new(&base_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");

    let mut target = dest_dir.join(&base_name);
    if target.exists() {
        // Reuse existing file if byte-identical.
        if file_matches_bytes(&target, &src_bytes) {
            let rel = target
                .strip_prefix(course_dir)
                .map_err(|_| "计算相对路径失败".to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            reject_unsafe_media_value(&rel)?;
            return Ok(rel);
        }
        let mut found = None;
        for n in 2..=999 {
            let alt = if ext.is_empty() {
                format!("{stem}-{n}")
            } else {
                format!("{stem}-{n}.{ext}")
            };
            let cand = dest_dir.join(alt);
            if !cand.exists() {
                found = Some(cand);
                break;
            }
            if file_matches_bytes(&cand, &src_bytes) {
                let rel = cand
                    .strip_prefix(course_dir)
                    .map_err(|_| "计算相对路径失败".to_string())?
                    .to_string_lossy()
                    .replace('\\', "/");
                reject_unsafe_media_value(&rel)?;
                return Ok(rel);
            }
        }
        target = found.unwrap_or_else(|| {
            let suffix = &uuid::Uuid::new_v4().simple().to_string()[..6];
            dest_dir.join(if ext.is_empty() {
                format!("{stem}-{suffix}")
            } else {
                format!("{stem}-{suffix}.{ext}")
            })
        });
    }

    std::fs::write(&target, &src_bytes)
        .map_err(|e| format!("复制媒体文件失败：{} ({e})", target.display()))?;

    let rel = target
        .strip_prefix(course_dir)
        .map_err(|_| "计算相对路径失败".to_string())?
        .to_string_lossy()
        .replace('\\', "/");
    reject_unsafe_media_value(&rel)?;
    Ok(rel)
}

/// Find the enclosing Flutter repository root or author workspace root for `course_dir`.
pub fn find_workspace_or_repo_root(course_dir: &Path) -> Option<PathBuf> {
    // 1. Author workspace (`<ws>/workspace.json` + `<ws>/course/`)
    if let Some(parent) = course_dir.parent() {
        if parent.join("workspace.json").is_file() {
            return Some(parent.to_path_buf());
        }
    }
    // 2. Flutter repository root (`pubspec.yaml` or top-level `assets/sounds`)
    course_dir
        .ancestors()
        .find(|a| a.join("pubspec.yaml").is_file() || a.join("assets").join("sounds").is_dir())
        .map(Path::to_path_buf)
}

/// Unified, canonical asset resolution across `course_dir`, author workspaces (`workspace.json` /
/// parent), repository root (`assets/...`), and bare listening audio IDs
/// (`assets/sounds/<lang_dir>/listening/<id>.mp3` plus legacy fallbacks).
///
/// Mirrors `tool/course_cli.py`, `export_author_workspace.py`, and `teacher/preview_media.py`.
pub fn resolve_course_asset_path(
    course_dir: &Path,
    language: &str,
    asset_ref: &str,
) -> Option<PathBuf> {
    let trimmed = asset_ref.trim();
    if trimmed.is_empty() || is_internal_media_uri(trimmed) {
        return None;
    }
    if reject_unsafe_media_value(trimmed).is_err() {
        return None;
    }

    let norm = trimmed.replace('\\', "/");
    if norm.starts_with("media/media/") {
        return None;
    }
    let mut roots: Vec<PathBuf> = vec![course_dir.to_path_buf()];
    if let Some(parent) = course_dir.parent() {
        if !roots.iter().any(|r| r == parent) {
            roots.push(parent.to_path_buf());
        }
    }
    if let Some(repo) = find_workspace_or_repo_root(course_dir) {
        if !roots.iter().any(|r| r == &repo) {
            roots.push(repo);
        }
    }

    // 1. Direct relative path (e.g. `media/images/a.png`, `assets/images/ayse.png`)
    if norm.contains('/') {
        for root in &roots {
            let cand = root.join(&norm);
            if cand.is_file() {
                return Some(cand);
            }
        }
        return None;
    }

    // 2. Bare listening audio ID (e.g. `nt-u1-listen-1-words`)
    let lang_dir = language_sound_dir(language);
    let raw_code = language
        .trim()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let filename = if norm.ends_with(".mp3")
        || norm.ends_with(".wav")
        || norm.ends_with(".ogg")
        || norm.ends_with(".m4a")
        || norm.ends_with(".opus")
    {
        norm.clone()
    } else {
        format!("{norm}.mp3")
    };

    let rel_candidates = [
        format!("assets/sounds/{lang_dir}/listening/{filename}"),
        format!("assets/sounds/{raw_code}/listening/{filename}"),
        format!("assets/sounds/listening/{filename}"),
        format!("media/audio/{filename}"),
        format!("media/{filename}"),
    ];
    for root in &roots {
        for rel in &rel_candidates {
            let cand = root.join(rel);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// Fast batched/cached course asset resolver that computes root directories once and
/// pre-scans candidate directories to eliminate thousands of redundant `stat()` syscalls
/// during lint passes or UI rendering.
pub struct CourseAssetResolver {
    roots: Vec<PathBuf>,
    /// Precomputed, deduplicated candidate directories for bare listening audio IDs.
    bare_id_dirs: Vec<PathBuf>,
    /// Pre-indexed directory listings: `dir_path -> Some(exact filenames)` or `None` if dir missing.
    dir_entries: std::collections::HashMap<PathBuf, Option<std::collections::HashSet<String>>>,
    /// Memoized resolution cache: `asset_ref -> Option<PathBuf>`.
    cache: std::collections::HashMap<String, Option<PathBuf>>,
    /// Reusable scratch PathBuf to avoid per-asset `root.join(parent)` allocations.
    scratch_dir: PathBuf,
}

impl CourseAssetResolver {
    pub fn new(course_dir: &Path, language: &str) -> Self {
        let mut roots: Vec<PathBuf> = vec![course_dir.to_path_buf()];
        if let Some(parent) = course_dir.parent() {
            if !roots.iter().any(|r| r == parent) {
                roots.push(parent.to_path_buf());
            }
        }
        if let Some(repo) = find_workspace_or_repo_root(course_dir) {
            if !roots.iter().any(|r| r == &repo) {
                roots.push(repo);
            }
        }
        let lang_dir = language_sound_dir(language);
        let raw_code = language
            .trim()
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let subdirs = [
            format!("assets/sounds/{lang_dir}/listening"),
            format!("assets/sounds/{raw_code}/listening"),
            "assets/sounds/listening".to_string(),
            "media/audio".to_string(),
            "media".to_string(),
        ];
        let mut bare_id_dirs = Vec::with_capacity(roots.len() * subdirs.len());
        for root in &roots {
            for sub in &subdirs {
                let full_dir = root.join(sub);
                if !bare_id_dirs.iter().any(|d| d == &full_dir) {
                    bare_id_dirs.push(full_dir);
                }
            }
        }
        Self {
            roots,
            bare_id_dirs,
            dir_entries: std::collections::HashMap::new(),
            cache: std::collections::HashMap::new(),
            scratch_dir: PathBuf::new(),
        }
    }

    fn dir_contains_file_in(
        dir_entries: &mut std::collections::HashMap<
            PathBuf,
            Option<std::collections::HashSet<String>>,
        >,
        dir: &Path,
        filename: &str,
    ) -> bool {
        if let Some(entry) = dir_entries.get(dir) {
            return entry.as_ref().is_some_and(|set| set.contains(filename));
        }
        let scanned = std::fs::read_dir(dir).ok().map(|rd| {
            let mut set = std::collections::HashSet::new();
            for item in rd.flatten() {
                if let Some(name) = item.file_name().to_str() {
                    if item.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                        set.insert(name.to_string());
                    }
                }
            }
            set
        });
        let hit = scanned.as_ref().is_some_and(|set| set.contains(filename));
        dir_entries.insert(dir.to_path_buf(), scanned);
        hit
    }

    /// Check whether `asset_ref` resolves to an existing file without cloning a `PathBuf`.
    pub fn exists(&mut self, asset_ref: &str) -> bool {
        let trimmed = asset_ref.trim();
        if trimmed.is_empty() || is_internal_media_uri(trimmed) {
            return false;
        }
        if let Some(cached) = self.cache.get(trimmed) {
            return cached.is_some();
        }
        self.resolve(trimmed).is_some()
    }

    pub fn resolve(&mut self, asset_ref: &str) -> Option<PathBuf> {
        let trimmed = asset_ref.trim();
        if trimmed.is_empty() || is_internal_media_uri(trimmed) {
            return None;
        }
        if let Some(cached) = self.cache.get(trimmed) {
            return cached.clone();
        }
        if reject_unsafe_media_value(trimmed).is_err() {
            self.cache.insert(trimmed.to_string(), None);
            return None;
        }
        let norm: std::borrow::Cow<'_, str> = if trimmed.contains('\\') {
            std::borrow::Cow::Owned(trimmed.replace('\\', "/"))
        } else {
            std::borrow::Cow::Borrowed(trimmed)
        };
        if norm.starts_with("media/media/") {
            self.cache.insert(trimmed.to_string(), None);
            return None;
        }

        let resolved = if norm.contains('/') {
            let mut found = None;
            let rel_path = Path::new(norm.as_ref());
            let rel_parent = rel_path.parent();
            let rel_fname = rel_path.file_name().and_then(|s| s.to_str());
            for root in &self.roots {
                if let (Some(p), Some(fname)) = (rel_parent, rel_fname) {
                    if p.as_os_str().is_empty() {
                        if Self::dir_contains_file_in(&mut self.dir_entries, root, fname) {
                            found = Some(root.join(fname));
                            break;
                        }
                    } else {
                        self.scratch_dir.clear();
                        self.scratch_dir.push(root);
                        self.scratch_dir.push(p);
                        if Self::dir_contains_file_in(
                            &mut self.dir_entries,
                            &self.scratch_dir,
                            fname,
                        ) {
                            found = Some(self.scratch_dir.join(fname));
                            break;
                        }
                    }
                } else {
                    let cand = root.join(norm.as_ref());
                    if cand.is_file() {
                        found = Some(cand);
                        break;
                    }
                }
            }
            found
        } else {
            let filename: std::borrow::Cow<'_, str> = if norm.ends_with(".mp3")
                || norm.ends_with(".wav")
                || norm.ends_with(".ogg")
                || norm.ends_with(".m4a")
                || norm.ends_with(".opus")
            {
                std::borrow::Cow::Borrowed(norm.as_ref())
            } else {
                std::borrow::Cow::Owned(format!("{norm}.mp3"))
            };
            let mut found = None;
            for full_dir in &self.bare_id_dirs {
                if Self::dir_contains_file_in(&mut self.dir_entries, full_dir, &filename) {
                    found = Some(full_dir.join(filename.as_ref()));
                    break;
                }
            }
            found
        };

        self.cache.insert(trimmed.to_string(), resolved.clone());
        resolved
    }
}
