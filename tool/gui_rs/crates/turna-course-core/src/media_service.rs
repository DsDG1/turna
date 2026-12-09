//! Safe course media picker, copy service, and unified asset path resolution.
//!
//! Mirrors `tool/gui/src/backend/course_media.py`, `application/media_service.py`,
//! and `tool/course_cli.py` audio/media resolution.

use std::path::{Component, Path, PathBuf};

pub const ALLOWED_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "svg"];
pub const ALLOWED_AUDIO_EXTENSIONS: &[&str] =
    &["mp3", "ogg", "wav", "m4a", "aac", "opus", "flac"];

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
pub fn language_sound_dir(language: &str) -> String {
    let base = language
        .trim()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match base.as_str() {
        "tr" => "turkish".to_string(),
        "fr" => "french".to_string(),
        "de" => "german".to_string(),
        "es" => "spanish".to_string(),
        "ja" => "japanese".to_string(),
        "ko" => "korean".to_string(),
        "zh" => "chinese".to_string(),
        "en" => "english".to_string(),
        "ar" => "arabic".to_string(),
        "ru" => "russian".to_string(),
        "it" => "italian".to_string(),
        "pt" => "portuguese".to_string(),
        other if !other.is_empty() => other.to_string(),
        _ => "turkish".to_string(),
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
        if std::fs::read(&target).is_ok_and(|existing| existing == src_bytes) {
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
            if std::fs::read(&cand).is_ok_and(|existing| existing == src_bytes) {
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
    if trimmed.is_empty() || is_internal_media_uri(trimmed) || trimmed.contains("://") {
        return None;
    }

    let norm = trimmed.replace('\\', "/");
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
