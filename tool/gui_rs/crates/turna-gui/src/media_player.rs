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
static LAST_PLAY_ERROR: Mutex<Option<(String, String)>> = Mutex::new(None);

/// Build a properly escaped `file://` URI from a local OS path so `#`, `?`, `%`, and spaces
/// are percent-encoded instead of being misinterpreted as URI fragments or query strings.
pub fn path_to_file_uri_encoded(raw: &str) -> String {
    let slash_path = raw.replace('\\', "/");
    let mut encoded = String::with_capacity(slash_path.len() + 16);
    for ch in slash_path.chars() {
        match ch {
            '%' => encoded.push_str("%25"),
            '#' => encoded.push_str("%23"),
            '?' => encoded.push_str("%3F"),
            ' ' => encoded.push_str("%20"),
            _ => encoded.push(ch),
        }
    }
    if let Some(unc) = encoded.strip_prefix("//") {
        format!("file://{unc}")
    } else if encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}

/// Strip Windows `\\?\` / `\\?\UNC\` verbatim path prefix so `.NET [Uri]::new(...)`
/// and `file:///` image loaders accept the path cleanly.
pub fn normalize_os_path_str(path: &Path) -> String {
    let abs = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let raw = abs.to_string_lossy().to_string();
    #[cfg(target_os = "windows")]
    {
        if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{unc}");
        }
        if let Some(stripped) = raw.strip_prefix(r"\\?\") {
            return stripped.to_string();
        }
    }
    raw
}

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
    let abs_str = normalize_os_path_str(path);
    if !path.is_file() {
        let msg = format!("音频文件不存在：{}", path.display());
        if let Ok(mut err) = LAST_PLAY_ERROR.lock() {
            *err = Some((abs_str, msg.clone()));
        }
        return Err(msg);
    }
    stop_audio();
    if let Ok(mut err) = LAST_PLAY_ERROR.lock() {
        if err.as_ref().is_some_and(|(k, _)| k == &abs_str) {
            *err = None;
        }
    }

    #[cfg(target_os = "windows")]
    let child = {
        let uri_escaped = path_to_file_uri_encoded(&abs_str).replace('\'', "''");
        // Use WPF MediaPlayer (supports MP3/WAV/M4A/WMA natively on Windows without extra deps).
        // Handle MediaFailed, MediaEnded, positive duration check, and a bounded wall-clock timeout.
        let ps_script = format!(
            "Add-Type -AssemblyName presentationCore; \
             $failed = $false; \
             $ended = $false; \
             $p = New-Object System.Windows.Media.MediaPlayer; \
             $p.Add_MediaFailed({{ $script:failed = $true }}); \
             $p.Add_MediaEnded({{ $script:ended = $true }}); \
             $p.Open([Uri]::new('{uri_escaped}')); \
             $p.Play(); \
             $sw = [System.Diagnostics.Stopwatch]::StartNew(); \
             Start-Sleep -Milliseconds 300; \
             while (-not $failed -and -not $ended -and $sw.Elapsed.TotalSeconds -lt 180) {{ \
               if ($p.NaturalDuration.HasTimeSpan -and $p.NaturalDuration.TimeSpan.TotalSeconds -gt 0 -and $p.Position -ge $p.NaturalDuration.TimeSpan) {{ break }}; \
               if (-not $p.NaturalDuration.HasTimeSpan -and $sw.Elapsed.TotalSeconds -gt 8) {{ break }}; \
               Start-Sleep -Milliseconds 120; \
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
            Command::new("mpv")
                .args(["--no-video", "--really-quiet", &abs_str])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        })
        .or_else(|_| {
            Command::new("mpg123")
                .args(["-q", &abs_str])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        })
        .or_else(|_| {
            Command::new("paplay")
                .arg(&abs_str)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        })
        .map_err(|e| format!("启动音频播放失败（请安装 ffplay/mpv/mpg123）: {e}"))?;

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
    let abs_str = normalize_os_path_str(path);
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
                        if let Err(e) = play_audio_file(abs) {
                            let key = normalize_os_path_str(abs);
                            if let Ok(mut guard) = LAST_PLAY_ERROR.lock() {
                                *guard = Some((key, e));
                            }
                        }
                    }
                    ui.weak(format!("🔊 {trimmed}"));
                    let key = normalize_os_path_str(abs);
                    if let Ok(err) = LAST_PLAY_ERROR.lock() {
                        if let Some((err_key, e)) = err.as_ref() {
                            if err_key == &key {
                                ui.colored_label(WARN_AMBER, RichText::new(e).small());
                            }
                        }
                    }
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
            let uri = path_to_file_uri_encoded(&normalize_os_path_str(&abs));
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

#[cfg(test)]
mod tests {
    use super::path_to_file_uri_encoded;

    #[test]
    fn file_uri_encodes_hash_question_percent_and_spaces() {
        assert_eq!(
            path_to_file_uri_encoded(r"C:\courses\unit #1\100% test?.mp3"),
            "file:///C:/courses/unit%20%231/100%25%20test%3F.mp3"
        );
        assert_eq!(
            path_to_file_uri_encoded(r"\\nas\share\a#b.wav"),
            "file://nas/share/a%23b.wav"
        );
    }
}
