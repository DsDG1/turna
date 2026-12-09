//! Lightweight cross-platform local audio preview player & course image preview helper.
//!
//! Mirrors `tool/gui/src/teacher/preview_media.py` (`PreviewAudioBar` & `PreviewImageWidget`).

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

use egui::{RichText, Ui, Vec2};

use crate::theme::{BRAND_TEAL, WARN_AMBER};

static ACTIVE_PLAYER: Mutex<Option<Child>> = Mutex::new(None);
static ACTIVE_PATH: Mutex<Option<String>> = Mutex::new(None);

/// Stop any currently playing local audio preview.
pub fn stop_audio() {
    if let Ok(mut guard) = ACTIVE_PLAYER.lock() {
        if let Some(mut child) = guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    if let Ok(mut p) = ACTIVE_PATH.lock() {
        *p = None;
    }
}

/// Play a local audio file (MP3/WAV/M4A/OGG) in a managed background process.
pub fn play_audio_file(path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err(format!("音频文件不存在：{}", path.display()));
    }
    stop_audio();

    let abs = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let abs_str = abs.to_string_lossy().to_string();

    #[cfg(target_os = "windows")]
    let child = {
        let escaped = abs_str.replace('\'', "''");
        // Use WPF MediaPlayer (supports MP3/WAV/M4A/WMA natively on Windows without extra deps)
        let ps_script = format!(
            "Add-Type -AssemblyName presentationCore; \
             $p = New-Object System.Windows.Media.MediaPlayer; \
             $p.Open([Uri]::new('{escaped}')); \
             $p.Play(); \
             Start-Sleep -Milliseconds 350; \
             while ($p.Position -lt $p.NaturalDuration.TimeSpan -or -not $p.NaturalDuration.HasTimeSpan) {{ \
               Start-Sleep -Milliseconds 150; \
               if ($p.NaturalDuration.HasTimeSpan -and $p.Position -ge $p.NaturalDuration.TimeSpan) {{ break }} \
             }}; \
             $p.Close()"
        );
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps_script])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动音频播放失败: {e}"))?
    };

    #[cfg(target_os = "macos")]
    let child = Command::new("afplay")
        .arg(&abs_str)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动 afplay 失败: {e}"))?;

    #[cfg(all(unix, not(target_os = "macos")))]
    let child = Command::new("ffplay")
        .args(["-nodisp", "-autoexit", "-loglevel", "quiet", &abs_str])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .or_else(|_| {
            Command::new("paplay")
                .arg(&abs_str)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        })
        .map_err(|e| format!("启动音频播放失败: {e}"))?;

    if let Ok(mut guard) = ACTIVE_PLAYER.lock() {
        *guard = Some(child);
    }
    if let Ok(mut p) = ACTIVE_PATH.lock() {
        *p = Some(abs_str);
    }
    Ok(())
}

pub fn is_playing(path: &Path) -> bool {
    let mut alive = false;
    if let Ok(mut guard) = ACTIVE_PLAYER.lock() {
        if let Some(child) = guard.as_mut() {
            match child.try_wait() {
                Ok(None) => alive = true,
                _ => {
                    *guard = None;
                }
            }
        }
    }
    if !alive {
        if let Ok(mut p) = ACTIVE_PATH.lock() {
            *p = None;
        }
        return false;
    }
    let abs = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let abs_str = abs.to_string_lossy().to_string();
    ACTIVE_PATH
        .lock()
        .ok()
        .and_then(|p| p.as_ref().map(|s| s == &abs_str))
        .unwrap_or(false)
}

/// Resolve a course media asset path using the unified `turna-course-core` resolver
/// (supports `media/...`, `assets/...`, workspace/repo roots, and bare listening audio IDs).
pub fn resolve_course_asset_for_lang(
    course_dir: Option<&Path>,
    language: &str,
    rel: &str,
) -> Option<PathBuf> {
    let trimmed = rel.trim();
    if trimmed.is_empty() {
        return None;
    }
    let p = Path::new(trimmed);
    if p.is_absolute() {
        return Some(p.to_path_buf());
    }
    let dir = course_dir?;
    turna_course_core::resolve_course_asset_path(dir, language, trimmed)
        .or_else(|| Some(dir.join(trimmed)))
}

/// Resolve a course-relative media asset path (defaults to `"tr"` language fallback).
#[allow(dead_code)]
pub fn resolve_course_asset(course_dir: Option<&Path>, rel: &str) -> Option<PathBuf> {
    resolve_course_asset_for_lang(course_dir, "tr", rel)
}

/// Reusable audio preview bar widget (Play / Stop + existence badge).
#[allow(dead_code)]
pub fn show_audio_preview_bar(ui: &mut Ui, course_dir: Option<&Path>, rel_path: &str) {
    show_audio_preview_bar_for_lang(ui, course_dir, "tr", rel_path);
}

pub fn show_audio_preview_bar_for_lang(
    ui: &mut Ui,
    course_dir: Option<&Path>,
    language: &str,
    rel_path: &str,
) {
    let trimmed = rel_path.trim();
    if trimmed.is_empty() {
        return;
    }
    let resolved = resolve_course_asset_for_lang(course_dir, language, trimmed);
    ui.horizontal(|ui| {
        if let Some(ref abs) = resolved {
            if abs.is_file() {
                let playing = is_playing(abs);
                if playing {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(250));
                    if ui.small_button("⏹ 停止").clicked() {
                        stop_audio();
                    }
                    ui.colored_label(BRAND_TEAL, format!("🔊 播放中：{trimmed}"));
                } else {
                    if ui.small_button("▶ 试听").clicked() {
                        let _ = play_audio_file(abs);
                    }
                    ui.weak(format!("🔊 {trimmed}"));
                }
            } else {
                ui.colored_label(WARN_AMBER, format!("⚠ 音频缺失：{trimmed}"));
            }
        } else {
            ui.weak(format!("🔊 {trimmed}"));
        }
    });
}

/// Reusable raster/SVG image preview widget (using egui_extras file/image/svg loaders).
#[allow(dead_code)]
pub fn show_image_preview(ui: &mut Ui, course_dir: Option<&Path>, rel_path: &str, max_size: Vec2) {
    show_image_preview_for_lang(ui, course_dir, "tr", rel_path, max_size);
}

pub fn show_image_preview_for_lang(
    ui: &mut Ui,
    course_dir: Option<&Path>,
    language: &str,
    rel_path: &str,
    max_size: Vec2,
) {
    let trimmed = rel_path.trim();
    if trimmed.is_empty() {
        return;
    }
    if let Some(abs) = resolve_course_asset_for_lang(course_dir, language, trimmed) {
        if abs.is_file() {
            let norm = abs.to_string_lossy().replace('\\', "/");
            let uri = if norm.starts_with('/') {
                format!("file://{norm}")
            } else {
                format!("file:///{norm}")
            };
            ui.add(
                egui::Image::new(uri)
                    .max_size(max_size)
                    .corner_radius(6.0),
            );
        } else {
            ui.colored_label(
                WARN_AMBER,
                RichText::new(format!("⚠ 图片文件不存在：{trimmed}")).small(),
            );
        }
    }
}
