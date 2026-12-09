//! Safe course media picker / copy service.
//!
//! Mirrors `tool/gui/src/application/media_service.py`.

use std::path::{Component, Path};

pub const ALLOWED_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "svg"];
pub const ALLOWED_AUDIO_EXTENSIONS: &[&str] = &["mp3", "wav", "ogg", "m4a", "aac", "flac"];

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

/// Reject unsafe relative media values (path traversal, absolute paths, URL schemes).
pub fn reject_unsafe_media_value(value: &str) -> Result<(), String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    if trimmed.contains("://") || trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return Err(format!("不允许使用绝对路径或 URL：{trimmed}"));
    }
    if trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':' {
        return Err(format!("不允许使用带盘符的路径：{trimmed}"));
    }
    for comp in Path::new(trimmed).components() {
        if matches!(comp, Component::ParentDir | Component::RootDir | Component::Prefix(_)) {
            return Err(format!("媒体路径包含越界片段：{trimmed}"));
        }
    }
    Ok(())
}

/// Sanitize a filename to ASCII/safe characters while keeping the extension.
pub fn safe_filename(raw: &str) -> String {
    let path = Path::new(raw);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("asset");
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let mut clean_stem = String::new();
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            clean_stem.push(ch);
        } else if ch.is_whitespace() || ch == '.' {
            if !clean_stem.ends_with('_') {
                clean_stem.push('_');
            }
        }
    }
    let clean_stem = clean_stem.trim_matches('_');
    let clean_stem = if clean_stem.is_empty() {
        "asset"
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
        .unwrap_or("asset");
    let base_name = safe_filename(raw_name);
    let mut target = dest_dir.join(&base_name);
    if target.exists() {
        let stem = Path::new(&base_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("asset");
        let suffix = &uuid::Uuid::new_v4().simple().to_string()[..6];
        let alt = if ext.is_empty() {
            format!("{stem}_{suffix}")
        } else {
            format!("{stem}_{suffix}.{ext}")
        };
        target = dest_dir.join(alt);
    }

    std::fs::copy(source, &target)
        .map_err(|e| format!("复制媒体文件失败：{} ({e})", target.display()))?;

    let rel = target
        .strip_prefix(course_dir)
        .map_err(|_| "计算相对路径失败".to_string())?
        .to_string_lossy()
        .replace('\\', "/");
    reject_unsafe_media_value(&rel)?;
    Ok(rel)
}
