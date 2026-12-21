//! Lightweight cross-platform local audio preview player & course image preview helper.
//!
//! Mirrors the retired Python editor (`PreviewAudioBar` & `PreviewImageWidget`).

use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use egui::{ImageSource, RichText, Ui, Vec2};

static ACTIVE_PATH: Mutex<Option<String>> = Mutex::new(None);
static LAST_PLAY_ERROR: Mutex<Option<(String, String)>> = Mutex::new(None);
static HAS_ACTIVE_PLAYER: AtomicBool = AtomicBool::new(false);
static HAS_PLAY_ERROR: AtomicBool = AtomicBool::new(false);

enum AudioCmd {
    Play { abs_str: String },
    Stop,
}

static AUDIO_WORKER: OnceLock<mpsc::Sender<AudioCmd>> = OnceLock::new();

fn clear_active_if_matches(abs_str: &str) {
    if let Ok(mut p) = ACTIVE_PATH.lock() {
        if p.as_deref() == Some(abs_str) {
            *p = None;
            HAS_ACTIVE_PLAYER.store(false, Ordering::Relaxed);
        }
    }
}

fn spawn_audio_process(abs_str: &str) -> Result<Child, String> {
    #[cfg(target_os = "windows")]
    {
        let uri_escaped = path_to_file_uri_encoded(abs_str).replace('\'', "''");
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
            .args([
                "-NoProfile",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &ps_script,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动音频播放失败: {e}"))
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("afplay")
            .arg(abs_str)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("启动 afplay 失败: {e}"))
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("ffplay")
            .args(["-nodisp", "-autoexit", "-loglevel", "quiet", abs_str])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .or_else(|_| {
                Command::new("mpv")
                    .args(["--no-video", "--really-quiet", abs_str])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
            })
            .or_else(|_| {
                Command::new("mpg123")
                    .args(["-q", abs_str])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
            })
            .or_else(|_| {
                Command::new("paplay")
                    .arg(abs_str)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
            })
            .map_err(|e| format!("启动音频播放失败（请安装 ffplay/mpv/mpg123）: {e}"))
    }
}

fn audio_worker() -> &'static mpsc::Sender<AudioCmd> {
    AUDIO_WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<AudioCmd>();
        let _ = std::thread::Builder::new()
            .name("turna-audio-worker".to_string())
            .spawn(move || {
                let mut active_child: Option<(Child, String)> = None;
                loop {
                    let cmd = if active_child.is_some() {
                        match rx.recv_timeout(Duration::from_millis(200)) {
                            Ok(c) => Some(c),
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                if let Some((ref mut child, ref played_abs)) = active_child {
                                    match child.try_wait() {
                                        Ok(None) => {}
                                        _ => {
                                            clear_active_if_matches(played_abs);
                                            active_child = None;
                                        }
                                    }
                                }
                                None
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    } else {
                        match rx.recv() {
                            Ok(c) => Some(c),
                            Err(_) => break,
                        }
                    };
                    if let Some(cmd) = cmd {
                        match cmd {
                            AudioCmd::Stop => {
                                if let Some((mut child, _)) = active_child.take() {
                                    let _ = child.kill();
                                    let _ = child.wait();
                                }
                            }
                            AudioCmd::Play { abs_str } => {
                                if let Some((mut child, _)) = active_child.take() {
                                    let _ = child.kill();
                                    let _ = child.wait();
                                }
                                match spawn_audio_process(&abs_str) {
                                    Ok(child) => {
                                        active_child = Some((child, abs_str));
                                    }
                                    Err(err_msg) => {
                                        clear_active_if_matches(&abs_str);
                                        if let Ok(mut err) = LAST_PLAY_ERROR.lock() {
                                            *err = Some((abs_str, err_msg));
                                            HAS_PLAY_ERROR.store(true, Ordering::Relaxed);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some((mut child, _)) = active_child.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            });
        tx
    })
}

struct CachedAssetInfo {
    course_dir: Option<PathBuf>,
    language: String,
    trimmed: String,
    checked_at: Instant,
    path: Option<PathBuf>,
    exists: bool,
    normalized_abs: String,
    file_uri: String,
}

static ASSET_CACHE: OnceLock<Mutex<HashMap<u64, Arc<CachedAssetInfo>>>> = OnceLock::new();

const ASSET_CACHE_TTL: Duration = Duration::from_secs(30);

#[inline]
fn hash_asset_key(course_dir: Option<&Path>, language: &str, trimmed: &str) -> u64 {
    let mut h = DefaultHasher::new();
    course_dir.hash(&mut h);
    0xFF_u8.hash(&mut h);
    language.hash(&mut h);
    0xFE_u8.hash(&mut h);
    trimmed.hash(&mut h);
    h.finish()
}

/// Explicitly clear cached media asset existence/path entries (call on course switch, save, or media edit).
pub fn invalidate_asset_cache() {
    if let Some(cache) = ASSET_CACHE.get() {
        if let Ok(mut guard) = cache.lock() {
            guard.clear();
        }
    }
}

fn lookup_cached_asset(
    course_dir: Option<&Path>,
    language: &str,
    trimmed: &str,
) -> Arc<CachedAssetInfo> {
    let key_hash = hash_asset_key(course_dir, language, trimmed);
    let cache = ASSET_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let now = Instant::now();
    let mut stale_prev: Option<Arc<CachedAssetInfo>> = None;

    if let Ok(guard) = cache.lock() {
        if let Some(info) = guard.get(&key_hash) {
            if info.course_dir.as_deref() == course_dir
                && info.language == language
                && info.trimmed == trimmed
            {
                if now.duration_since(info.checked_at) < ASSET_CACHE_TTL {
                    return Arc::clone(info);
                }
                stale_prev = Some(Arc::clone(info));
            }
        }
    }

    let resolved = resolve_course_asset_for_lang(course_dir, language, trimmed);
    let exists = resolved.as_ref().is_some_and(|abs| abs.is_file());
    let (normalized_abs, file_uri) = if exists {
        if let Some(ref prev) = stale_prev {
            if prev.exists && prev.path == resolved && !prev.normalized_abs.is_empty() {
                (prev.normalized_abs.clone(), prev.file_uri.clone())
            } else if let Some(ref abs) = resolved {
                let norm = normalize_os_path_str(abs);
                let uri = path_to_file_uri_encoded(&norm);
                (norm, uri)
            } else {
                (String::new(), String::new())
            }
        } else if let Some(ref abs) = resolved {
            let norm = normalize_os_path_str(abs);
            let uri = path_to_file_uri_encoded(&norm);
            (norm, uri)
        } else {
            (String::new(), String::new())
        }
    } else {
        (String::new(), String::new())
    };

    let entry = Arc::new(CachedAssetInfo {
        course_dir: course_dir.map(Path::to_path_buf),
        language: language.to_string(),
        trimmed: trimmed.to_string(),
        checked_at: now,
        path: resolved,
        exists,
        normalized_abs,
        file_uri,
    });

    if let Ok(mut guard) = cache.lock() {
        if guard.len() > 8192 {
            guard.clear();
        }
        guard.insert(key_hash, Arc::clone(&entry));
    }
    entry
}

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

/// Stop any currently playing local audio preview (non-blocking; kills child on worker thread).
pub fn stop_audio() {
    if let Ok(mut p) = ACTIVE_PATH.lock() {
        *p = None;
    }
    HAS_ACTIVE_PLAYER.store(false, Ordering::Relaxed);
    if let Some(tx) = AUDIO_WORKER.get() {
        let _ = tx.send(AudioCmd::Stop);
    }
}

fn play_audio_normalized(abs_str: String) {
    if let Ok(mut err) = LAST_PLAY_ERROR.lock() {
        if err.as_ref().is_some_and(|(k, _)| k == &abs_str) {
            *err = None;
            HAS_PLAY_ERROR.store(false, Ordering::Relaxed);
        }
    }
    if let Ok(mut p) = ACTIVE_PATH.lock() {
        *p = Some(abs_str.clone());
    }
    HAS_ACTIVE_PLAYER.store(true, Ordering::Relaxed);
    let _ = audio_worker().send(AudioCmd::Play { abs_str });
}

/// Play a local audio file (MP3/WAV/M4A/OGG) in a managed background process (non-blocking).
#[allow(dead_code)]
pub fn play_audio_file(path: &Path) -> Result<(), String> {
    let abs_str = normalize_os_path_str(path);
    if !path.is_file() {
        let msg = format!("音频文件不存在：{}", path.display());
        if let Ok(mut err) = LAST_PLAY_ERROR.lock() {
            *err = Some((abs_str, msg.clone()));
            HAS_PLAY_ERROR.store(true, Ordering::Relaxed);
        }
        return Err(msg);
    }
    play_audio_normalized(abs_str);
    Ok(())
}

fn is_playing_normalized(abs_str: &str) -> bool {
    if !HAS_ACTIVE_PLAYER.load(Ordering::Relaxed) {
        return false;
    }
    ACTIVE_PATH
        .lock()
        .ok()
        .and_then(|p| p.as_ref().map(|s| s == abs_str))
        .unwrap_or(false)
}

#[allow(dead_code)]
pub fn is_playing(path: &Path) -> bool {
    if !HAS_ACTIVE_PLAYER.load(Ordering::Relaxed) {
        return false;
    }
    let abs_str = normalize_os_path_str(path);
    is_playing_normalized(&abs_str)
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
    let p = crate::theme::palette(ui.ctx());
    let info = lookup_cached_asset(course_dir, language, trimmed);
    ui.horizontal_wrapped(|ui| {
        if info.path.is_some() {
            if info.exists {
                let playing = is_playing_normalized(&info.normalized_abs);
                if playing {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(250));
                    if ui.small_button("停止").clicked() {
                        stop_audio();
                    }
                    ui.colored_label(p.accent_text, format!("播放中：{trimmed}"));
                } else {
                    if ui.small_button("试听").clicked() {
                        play_audio_normalized(info.normalized_abs.clone());
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(250));
                    }
                    ui.label(RichText::new(trimmed).small().color(p.text_muted));
                    if HAS_PLAY_ERROR.load(Ordering::Relaxed) {
                        if let Ok(err) = LAST_PLAY_ERROR.lock() {
                            if let Some((err_key, e)) = err.as_ref() {
                                if err_key == &info.normalized_abs {
                                    ui.colored_label(p.warn, RichText::new(e).small());
                                }
                            }
                        }
                    }
                }
            } else {
                ui.colored_label(
                    p.warn,
                    RichText::new(format!("音频缺失：{trimmed}")).small(),
                );
            }
        } else {
            ui.label(RichText::new(trimmed).small().color(p.text_muted));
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
    let p = crate::theme::palette(ui.ctx());
    let clamped_w = max_size.x.min((ui.available_width() - 8.0).max(80.0));
    let clamped_size = Vec2::new(clamped_w, max_size.y);
    let info = lookup_cached_asset(course_dir, language, trimmed);
    if info.path.is_some() {
        if info.exists {
            ui.add(
                egui::Image::new(ImageSource::Uri(Cow::Borrowed(info.file_uri.as_str())))
                    .max_size(clamped_size)
                    .corner_radius(6.0),
            );
        } else {
            ui.colored_label(
                p.warn,
                RichText::new(format!("图片文件不存在：{trimmed}")).small(),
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
