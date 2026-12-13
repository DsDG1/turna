//! Experience OS Peripheral, Deterministic & AI Skills.
//!
//! Includes:
//! - `ocr_skill`: local offline Tesseract CLI OCR + PDF text/render OCR with course-lang mapping
//! - `screenshot_skill`: in-memory RGBA -> PNG base64 -> multimodal AI UI review
//! - `voice_skill`: offline speech-to-text invoking configured `whisper-cli` (with Windows `System.Speech` fallback)
//! - `pos_skill`: deterministic POS detection (`Missing` / `Invalid` / `TagConflict`) + async LLM batch align
//! - `term_conflict_skill`: arbitration proposals for `detect_term_conflicts`
//! - `outline_skill`: zero-LLM indented/markdown/numbered bullet list -> valid `TemplateType` Units & Lessons
//! - `git_skill`: Git status / diff / AI commit message & AI diff explanation
//! - `save_brief` / `publish_brief`: post-save (with `lesson_count` & `placeholder_count`) & pre-publish briefs
//! - Resource skills: `select_resource_stubs`, `ai_fill_resource_stubs_batch`, `ai_batch_polish_resources`
//! - Listening skills: `ai_fill_listening_gaps_skill`, `ai_fill_listening_transcript_gap_skill`
//! - Lesson/Unit skills: `ai_regenerate_lesson_skill`, `ai_regenerate_unit_skill`,
//!   `ai_batch_regenerate_lessons_skill`, `ai_batch_regenerate_units_skill`, `ai_balance_lesson_skill`,
//!   `ai_spiral_vocab_unit_skill`, `ai_generate_reading_passage_skill`, `batch_set_lesson_template`
//! - Item skills: `convert_item_to_listening`, `ai_generate_similar_item`, `ai_boost_distractors`

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Cursor;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine as _;
use image::{ImageBuffer, ImageFormat, Rgba};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use turna_ai::{
    ai_edit_lesson, ai_edit_unit, regenerate_unit_in_section, AiClient, AiConfig, ChatMessage,
    ContentPart, ModelRole,
};
use turna_course_core::{
    audit_course, detect_term_conflicts, iter_lesson_interactions, normalize_item,
    switch_runtime_type, switch_template, CourseBundle, CourseStore, InteractionType, Lesson,
    ProblemLevel, Section, TemplateType, Unit, VocabEntry, POS_TAGS,
};

use crate::autopilot::{count_bundle_hygiene_signals, is_stub_tag_str};
use crate::patch::CoursePatch;

// ── 1. Local Offline OCR Skill (Tesseract CLI + PDF support) ───────────────

#[derive(Debug, Clone)]
pub struct OcrResult {
    pub ok: bool,
    pub text: String,
    pub engine: String,
    pub error: Option<String>,
}

pub fn is_tesseract_available() -> bool {
    Command::new("tesseract")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Map a Turna course language code (e.g. `"tr"`, `"fr"`, `"ja"`) to a Tesseract `-l` language pack list.
pub fn map_course_lang_to_tesseract(course_lang: &str) -> String {
    let raw = course_lang.trim();
    if raw.is_empty() {
        return "chi_sim+eng+tur".to_string();
    }
    if raw.contains('+') {
        return raw.to_string();
    }
    let primary = raw
        .split(['-', '_'])
        .next()
        .unwrap_or(raw)
        .to_ascii_lowercase();
    match primary.as_str() {
        "tr" | "tur" | "turkish" => "tur+chi_sim+eng".to_string(),
        "fr" | "fra" | "fre" | "french" => "fra+chi_sim+eng".to_string(),
        "de" | "deu" | "ger" | "german" => "deu+chi_sim+eng".to_string(),
        "es" | "spa" | "spanish" => "spa+chi_sim+eng".to_string(),
        "ja" | "jpn" | "japanese" => "jpn+chi_sim+eng".to_string(),
        "ko" | "kor" | "korean" => "kor+chi_sim+eng".to_string(),
        "ru" | "rus" | "russian" => "rus+chi_sim+eng".to_string(),
        "ar" | "ara" | "arabic" => "ara+chi_sim+eng".to_string(),
        "it" | "ita" | "italian" => "ita+chi_sim+eng".to_string(),
        "pt" | "por" | "portuguese" => "por+chi_sim+eng".to_string(),
        "zh" | "chi" | "chinese" => "chi_sim+eng".to_string(),
        "en" | "eng" | "english" => "eng+chi_sim".to_string(),
        _ => raw.to_string(),
    }
}

/// Run offline Tesseract OCR on an image file.
/// Extracted text is returned strictly to the caller and never logged.
pub fn run_ocr_skill(image_path: &Path, lang: &str) -> OcrResult {
    if !image_path.exists() {
        return OcrResult {
            ok: false,
            text: String::new(),
            engine: "tesseract".to_string(),
            error: Some(format!("文件不存在: {}", image_path.display())),
        };
    }
    let mapped_lang = map_course_lang_to_tesseract(lang);
    let lang_arg = mapped_lang.as_str();

    let attempt = |l: &str| {
        Command::new("tesseract")
            .arg(image_path)
            .arg("stdout")
            .arg("-l")
            .arg(l)
            .output()
    };

    let out = match attempt(lang_arg) {
        Ok(o) if o.status.success() => o,
        Ok(_) if lang_arg != "eng" => match attempt("eng") {
            Ok(o) => o,
            Err(e) => {
                return OcrResult {
                    ok: false,
                    text: String::new(),
                    engine: "tesseract".to_string(),
                    error: Some(format!(
                        "未检测到本机 tesseract CLI（请先安装 Tesseract OCR 并加入 PATH）: {e}"
                    )),
                };
            }
        },
        Ok(o) => o,
        Err(e) => {
            return OcrResult {
                ok: false,
                text: String::new(),
                engine: "tesseract".to_string(),
                error: Some(format!(
                    "未检测到本机 tesseract CLI（请先安装 Tesseract OCR 并加入 PATH）: {e}"
                )),
            };
        }
    };

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return OcrResult {
            ok: false,
            text: String::new(),
            engine: "tesseract".to_string(),
            error: Some(if stderr.is_empty() {
                format!("tesseract 返回非零退出码: {}", out.status)
            } else {
                stderr
            }),
        };
    }

    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    OcrResult {
        ok: true,
        text,
        engine: format!("tesseract ({lang_arg})"),
        error: None,
    }
}

/// Run offline text extraction / OCR on either a PDF file or an image file, automatically
/// mapping `course_lang` (`tr` -> `tur+chi_sim+eng`, `fr` -> `fra+chi_sim+eng`, etc.).
pub fn run_ocr_on_pdf_or_image(path: &Path, course_lang: &str) -> OcrResult {
    if !path.exists() {
        return OcrResult {
            ok: false,
            text: String::new(),
            engine: "ocr".to_string(),
            error: Some(format!("文件不存在: {}", path.display())),
        };
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let tess_lang = map_course_lang_to_tesseract(course_lang);

    if ext == "pdf" {
        // 1. Fast path: embedded text extraction via `pdftotext`
        if let Ok(out) = Command::new("pdftotext").arg(path).arg("-").output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !text.is_empty() {
                    return OcrResult {
                        ok: true,
                        text,
                        engine: "pdftotext".to_string(),
                        error: None,
                    };
                }
            }
        }

        // 2. Scanned PDF fallback: rasterize pages with `pdftoppm` or `mutool` then OCR each page
        let temp_dir = std::env::temp_dir().join(format!(
            "turna_pdf_ocr_{}",
            uuid::Uuid::new_v4().simple()
        ));
        if std::fs::create_dir_all(&temp_dir).is_err() {
            return OcrResult {
                ok: false,
                text: String::new(),
                engine: "pdf-ocr".to_string(),
                error: Some("无法创建 PDF OCR 临时目录".to_string()),
            };
        }

        let prefix = temp_dir.join("page");
        let rendered = Command::new("pdftoppm")
            .args(["-png", "-r", "200"])
            .arg(path)
            .arg(&prefix)
            .output()
            .is_ok_and(|o| o.status.success())
            || Command::new("mutool")
                .args(["draw", "-r", "200", "-o"])
                .arg(temp_dir.join("page-%03d.png"))
                .arg(path)
                .output()
                .is_ok_and(|o| o.status.success());

        if !rendered {
            let _ = std::fs::remove_dir_all(&temp_dir);
            return OcrResult {
                ok: false,
                text: String::new(),
                engine: "pdf-ocr".to_string(),
                error: Some(
                    "PDF 无法提取文本且未检测到 pdftotext / pdftoppm / mutool（请安装 Poppler 或 MuPDF，或先将 PDF 页面导出为图片再 OCR）"
                        .to_string(),
                ),
            };
        }

        let mut page_files: Vec<std::path::PathBuf> = std::fs::read_dir(&temp_dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok().map(|ent| ent.path()))
            .filter(|p| {
                p.extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("png"))
            })
            .collect();
        page_files.sort();

        let mut parts = Vec::new();
        let mut last_err: Option<String> = None;
        for page in &page_files {
            let res = run_ocr_skill(page, &tess_lang);
            if res.ok && !res.text.trim().is_empty() {
                parts.push(res.text);
            } else if res.error.is_some() {
                last_err = res.error;
            }
        }
        let _ = std::fs::remove_dir_all(&temp_dir);

        if parts.is_empty() {
            return OcrResult {
                ok: false,
                text: String::new(),
                engine: format!("pdf-ocr ({tess_lang})"),
                error: last_err.or_else(|| Some("PDF 页面 OCR 未识别出文字".to_string())),
            };
        }
        return OcrResult {
            ok: true,
            text: parts.join("\n\n"),
            engine: format!("pdf-ocr ({tess_lang}, {} 页)", parts.len()),
            error: None,
        };
    }

    if matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff"
    ) {
        return run_ocr_skill(path, &tess_lang);
    }

    OcrResult {
        ok: false,
        text: String::new(),
        engine: "ocr".to_string(),
        error: Some(format!("不支持的 OCR 文件格式: .{}", ext)),
    }
}

// ── 2. Native Framebuffer Screenshot Review Skill ──────────────────────────

/// Encode raw RGBA8 pixel data (from `egui::ColorImage`) into a PNG `data:image/png;base64,...` URL in memory.
pub fn encode_rgba_to_png_data_url(
    width: usize,
    height: usize,
    rgba: &[u8],
) -> Result<String, String> {
    let expected = width.saturating_mul(height).saturating_mul(4);
    if width == 0 || height == 0 || rgba.len() != expected {
        return Err(format!(
            "无效帧缓冲尺寸: {width}x{height} (bytes={}, expected={expected})",
            rgba.len()
        ));
    }
    let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
        ImageBuffer::from_raw(width as u32, height as u32, rgba.to_vec())
            .ok_or_else(|| "无法构造 RGBA 图像缓冲".to_string())?;
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png)
        .map_err(|e| format!("PNG 编码失败: {e}"))?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(buf.into_inner());
    Ok(format!("data:image/png;base64,{b64}"))
}

/// Send an in-memory UI screenshot to the configured multimodal AI model for read-only review.
pub async fn run_screenshot_skill(
    client: &AiClient,
    cfg: &AiConfig,
    width: usize,
    height: usize,
    rgba: &[u8],
    question: &str,
) -> Result<String, String> {
    let data_url = encode_rgba_to_png_data_url(width, height, rgba)?;
    let prompt = if question.trim().is_empty() {
        "请作为课程产品与 UI 审校专家，对当前 Turna 课程编辑器界面截图给出简洁、只读的中文审校报告：指出当前界面可见的数据问题、排版/信息密度问题和 3 条可执行优化建议。"
    } else {
        question.trim()
    };
    let parts = vec![
        ContentPart::Text {
            text: prompt.to_string(),
        },
        ContentPart::ImageUrl { url: data_url },
    ];
    client
        .chat_multimodal_parts(
            cfg,
            "你是 Turna 课程创作工作台的界面与内容只读审校助手，输出简洁清晰的中文要点，不伪造未看见的字段。",
            &parts,
            None,
        )
        .await
        .map_err(|e| e.to_string())
}

// ── 3. Offline Voice Recognition Skill ─────────────────────────────────────

pub const TRANSCRIPT_MAX_CHARS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceStatus {
    Idle,
    Listening,
    Transcribing,
    Ready,
    Unavailable,
    Error,
}

impl VoiceStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "就绪",
            Self::Listening => "正在聆听...",
            Self::Transcribing => "正在转写...",
            Self::Ready => "已填入输入框（请确认后按 Enter）",
            Self::Unavailable => "本机语音引擎不可用",
            Self::Error => "语音识别出错",
        }
    }
}

#[derive(Debug, Clone)]
pub struct VoiceCaptureResult {
    pub status: VoiceStatus,
    pub transcript: String,
    pub message: String,
}

pub fn clamp_transcript(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= TRANSCRIPT_MAX_CHARS {
        trimmed.to_string()
    } else {
        trimmed.chars().take(TRANSCRIPT_MAX_CHARS).collect()
    }
}

fn normalize_whisper_lang(lang: &str) -> String {
    let trimmed = lang.trim();
    if trimmed.is_empty() {
        return "auto".to_string();
    }
    trimmed
        .split(['-', '_'])
        .next()
        .unwrap_or("auto")
        .to_ascii_lowercase()
}

#[cfg(target_os = "windows")]
fn normalize_windows_culture(lang: &str) -> Option<String> {
    let trimmed = lang.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect::<String>()
        .replace('_', "-");
    if clean.is_empty() {
        return None;
    }
    let mapped = match clean.to_ascii_lowercase().as_str() {
        "zh" => "zh-CN".to_string(),
        "en" => "en-US".to_string(),
        "tr" => "tr-TR".to_string(),
        "fr" => "fr-FR".to_string(),
        "de" => "de-DE".to_string(),
        "es" => "es-ES".to_string(),
        "ja" => "ja-JP".to_string(),
        "ko" => "ko-KR".to_string(),
        _ => clean,
    };
    Some(mapped)
}

fn invoke_whisper_command(bin: &str, audio_file: Option<&Path>, lang: &str) -> VoiceCaptureResult {
    let whisper_lang = normalize_whisper_lang(lang);
    let mut cmd = Command::new(bin);
    if let Some(af) = audio_file {
        cmd.arg("-f").arg(af);
    }
    cmd.args(["-l", &whisper_lang, "-nt"]);

    match cmd.output() {
        Ok(out) if out.status.success() => {
            let text = clamp_transcript(&String::from_utf8_lossy(&out.stdout));
            if text.is_empty() {
                VoiceCaptureResult {
                    status: VoiceStatus::Idle,
                    transcript: String::new(),
                    message: "whisper-cli 未识别出清晰语音".to_string(),
                }
            } else {
                VoiceCaptureResult {
                    status: VoiceStatus::Ready,
                    transcript: text,
                    message: VoiceStatus::Ready.label().to_string(),
                }
            }
        }
        Ok(out) => {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            VoiceCaptureResult {
                status: VoiceStatus::Error,
                transcript: String::new(),
                message: if err.is_empty() {
                    format!("whisper-cli 执行失败（退出码 {}）", out.status)
                } else {
                    format!("whisper-cli 转写失败: {err}")
                },
            }
        }
        Err(e) => VoiceCaptureResult {
            status: VoiceStatus::Unavailable,
            transcript: String::new(),
            message: format!("无法启动 whisper-cli (`{bin}`): {e}"),
        },
    }
}

/// Transcribe an existing audio file with a configured `whisper-cli` binary (cross-platform).
pub fn run_voice_file_skill(
    whisper_cli_path: &str,
    audio_path: &Path,
    lang: &str,
) -> VoiceCaptureResult {
    let bin = whisper_cli_path.trim();
    if bin.is_empty() || !Path::new(bin).exists() {
        return VoiceCaptureResult {
            status: VoiceStatus::Unavailable,
            transcript: String::new(),
            message: format!("未找到配置的 whisper-cli 路径: {bin}"),
        };
    }
    if !audio_path.exists() {
        return VoiceCaptureResult {
            status: VoiceStatus::Error,
            transcript: String::new(),
            message: format!("音频文件不存在: {}", audio_path.display()),
        };
    }
    invoke_whisper_command(bin, Some(audio_path), lang)
}

/// Offline one-shot speech capture.
/// - When `whisper_cli_path` is provided and exists: invokes the configured CLI binary across
///   platforms (attempting local mic capture via `ffmpeg` into a temp WAV if available, or
///   invoking `whisper_cli_path -l <lang> -nt` directly).
/// - When `whisper_cli_path` is empty/`None`: falls back to Windows `System.Speech` honoring `lang`.
/// - Never auto-submits Enter; always returns closed-set `VoiceStatus` + clamped transcript.
pub fn run_voice_skill(whisper_cli_path: Option<&str>, lang: &str) -> VoiceCaptureResult {
    if let Some(bin) = whisper_cli_path.map(str::trim).filter(|s| !s.is_empty()) {
        if !Path::new(bin).exists() {
            return VoiceCaptureResult {
                status: VoiceStatus::Unavailable,
                transcript: String::new(),
                message: format!("未找到配置的 whisper-cli 路径: {bin}"),
            };
        }
        // Best-effort 5s WAV capture when `ffmpeg` is available; otherwise invoke `bin` directly
        // (supports `whisper-stream` or wrapper scripts that manage mic capture themselves).
        let temp_wav = std::env::temp_dir().join(format!(
            "turna_voice_{}.wav",
            uuid::Uuid::new_v4().simple()
        ));
        let recorded = try_capture_mic_wav(&temp_wav);
        let result = if recorded {
            invoke_whisper_command(bin, Some(&temp_wav), lang)
        } else {
            invoke_whisper_command(bin, None, lang)
        };
        let _ = std::fs::remove_file(&temp_wav);
        return result;
    }

    #[cfg(target_os = "windows")]
    {
        let culture_init = if let Some(culture) = normalize_windows_culture(lang) {
            format!(
                r#"
$rec = $null
try {{
    $ci = [System.Globalization.CultureInfo]::GetCultureInfo('{culture}')
    $rec = New-Object System.Speech.Recognition.SpeechRecognitionEngine($ci)
}} catch {{
    $rec = New-Object System.Speech.Recognition.SpeechRecognitionEngine
}}
"#
            )
        } else {
            "$rec = New-Object System.Speech.Recognition.SpeechRecognitionEngine\n".to_string()
        };
        let script = format!(
            r#"
Add-Type -AssemblyName System.Speech -ErrorAction Stop
{culture_init}
$rec.LoadGrammar((New-Object System.Speech.Recognition.DictationGrammar))
$rec.SetInputToDefaultAudioDevice()
$res = $rec.Recognize([TimeSpan]::FromSeconds(5))
if ($null -ne $res -and $res.Text) {{
    [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
    Write-Output $res.Text
}}
"#
        );
        match Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
        {
            Ok(out) if out.status.success() => {
                let text = clamp_transcript(&String::from_utf8_lossy(&out.stdout));
                if text.is_empty() {
                    VoiceCaptureResult {
                        status: VoiceStatus::Idle,
                        transcript: String::new(),
                        message: "5 秒内未检测到清晰语音".to_string(),
                    }
                } else {
                    VoiceCaptureResult {
                        status: VoiceStatus::Ready,
                        transcript: text,
                        message: VoiceStatus::Ready.label().to_string(),
                    }
                }
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let unavail = err.contains("No recognizer")
                    || err.contains("audio device")
                    || err.contains("System.Speech");
                VoiceCaptureResult {
                    status: if unavail {
                        VoiceStatus::Unavailable
                    } else {
                        VoiceStatus::Error
                    },
                    transcript: String::new(),
                    message: if unavail {
                        "当前系统未启用 Windows 离线语音识别器或缺少默认麦克风".to_string()
                    } else {
                        format!("离线语音识别失败: {err}")
                    },
                }
            }
            Err(e) => VoiceCaptureResult {
                status: VoiceStatus::Unavailable,
                transcript: String::new(),
                message: format!("无法启动系统语音引擎: {e}"),
            },
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = lang;
        VoiceCaptureResult {
            status: VoiceStatus::Unavailable,
            transcript: String::new(),
            message: "当前平台未配置本地离线语音引擎（可在设置中指定 whisper-cli 路径）"
                .to_string(),
        }
    }
}

fn try_capture_mic_wav(out_path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    let args: &[&str] = &[
        "-y",
        "-f",
        "avfoundation",
        "-i",
        ":0",
        "-t",
        "5",
        "-ar",
        "16000",
        "-ac",
        "1",
    ];
    #[cfg(target_os = "linux")]
    let args: &[&str] = &[
        "-y",
        "-f",
        "pulse",
        "-i",
        "default",
        "-t",
        "5",
        "-ar",
        "16000",
        "-ac",
        "1",
    ];
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let args: &[&str] = &[];

    if args.is_empty() {
        return false;
    }
    Command::new("ffmpeg")
        .args(args)
        .arg(out_path)
        .output()
        .is_ok_and(|o| o.status.success() && out_path.exists())
}

// ── 4. Deterministic + LLM POS Skill ───────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PosIssueKind {
    Missing,
    Invalid,
    TagConflict,
}

impl PosIssueKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Invalid => "invalid",
            Self::TagConflict => "conflict",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PosSuggestion {
    pub word_id: String,
    pub term: String,
    pub current_pos: String,
    pub suggested_pos: String,
    pub reason: String,
    pub issue_kind: PosIssueKind,
    pub conflicting_tags: Vec<String>,
}

#[inline]
fn canonical_pos(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    POS_TAGS
        .iter()
        .copied()
        .find(|&p| p.eq_ignore_ascii_case(trimmed))
}

/// Allocation-free check matching whether `run_pos_skill` would emit a `PosSuggestion` for `v`.
#[inline]
pub(crate) fn vocab_has_pos_issue(v: &VocabEntry) -> bool {
    let cur_raw = v
        .extra
        .get("pos")
        .and_then(|val| val.as_str())
        .unwrap_or("");
    let cur_trimmed = cur_raw.trim();
    let cur_valid = canonical_pos(cur_trimmed);

    let Some(valid_p) = cur_valid else {
        // Either Invalid (non-empty non-canonical) or Missing/TagConflict (empty/missing)
        return true;
    };

    let mut first_tag_pos: Option<&'static str> = None;
    for t in &v.tags {
        if let Some(p) = canonical_pos(t) {
            match first_tag_pos {
                None => {
                    if p != valid_p {
                        return true;
                    }
                    first_tag_pos = Some(p);
                }
                Some(prev) if prev != p => return true,
                Some(_) => {}
            }
        }
    }
    false
}

fn heuristic_pos(term: &str, translation: &str, cur_lower: &str) -> (&'static str, &'static str) {
    let lower = term.trim().to_lowercase();
    if cur_lower == "particle" {
        ("determiner", "particle 已在规范词性表中替换为 determiner")
    } else if lower.ends_with("mak") || lower.ends_with("mek") {
        ("verb", "以 -mak/-mek 结尾的土耳其语动词不定式")
    } else if matches!(lower.as_str(), "ben" | "sen" | "o" | "biz" | "siz" | "onlar") {
        ("pronoun", "常见人称代词")
    } else if matches!(lower.as_str(), "bu" | "şu" | "her" | "birçok" | "bazı") {
        ("determiner", "常见指示/限定词")
    } else if matches!(
        lower.as_str(),
        "merhaba" | "selam" | "evet" | "hayır" | "lütfen" | "teşekkürler" | "iyi günler"
    ) {
        ("interjection", "常见问候/叹词")
    } else if matches!(
        lower.as_str(),
        "sıfır"
            | "bir"
            | "iki"
            | "üç"
            | "dört"
            | "beş"
            | "altı"
            | "yedi"
            | "sekiz"
            | "dokuz"
            | "on"
    ) {
        ("numeral", "常见基数词")
    } else if matches!(lower.as_str(), "ve" | "ama" | "fakat" | "veya" | "çünkü") {
        ("conjunction", "常见连词")
    } else if translation.contains('的') && !translation.contains("东西") {
        ("adjective", "中文释义带「的」，疑似形容词")
    } else {
        ("noun", "默认回退名词，请作者抽检确认")
    }
}

/// Detect missing, invalid, AND tag-vs-POS conflict entries across `bundle.vocab`,
/// strictly aligned with canonical `turna_course_core::POS_TAGS`.
pub fn run_pos_skill(bundle: &CourseBundle) -> Vec<PosSuggestion> {
    let mut out = Vec::new();
    for v in &bundle.vocab {
        let cur_raw = v
            .extra
            .get("pos")
            .and_then(|val| val.as_str())
            .unwrap_or("");
        let cur_trimmed = cur_raw.trim();
        let cur_lower = cur_trimmed.to_ascii_lowercase();
        let cur_valid = canonical_pos(cur_trimmed);

        let mut tag_pos: Vec<String> = Vec::new();
        for t in &v.tags {
            if let Some(p) = canonical_pos(t) {
                if !tag_pos.iter().any(|x| x == p) {
                    tag_pos.push(p.to_string());
                }
            }
        }

        let issue_kind = if !cur_trimmed.is_empty() && cur_valid.is_none() {
            Some(PosIssueKind::Invalid)
        } else if cur_valid.is_none() {
            if tag_pos.len() > 1 {
                Some(PosIssueKind::TagConflict)
            } else {
                Some(PosIssueKind::Missing)
            }
        } else if let Some(valid_p) = cur_valid {
            if !tag_pos.is_empty() && (tag_pos.len() > 1 || tag_pos[0] != valid_p) {
                Some(PosIssueKind::TagConflict)
            } else {
                None
            }
        } else {
            None
        };

        let Some(kind) = issue_kind else {
            continue;
        };

        let (suggested, reason): (String, String) = match kind {
            PosIssueKind::Invalid => {
                let (s, r) = heuristic_pos(&v.term, &v.translation, &cur_lower);
                (s.to_string(), r.to_string())
            }
            PosIssueKind::Missing => {
                if tag_pos.len() == 1 {
                    (
                        tag_pos[0].clone(),
                        format!("从词条标签 `{}` 推断规范词性", tag_pos[0]),
                    )
                } else {
                    let (s, r) = heuristic_pos(&v.term, &v.translation, &cur_lower);
                    (s.to_string(), r.to_string())
                }
            }
            PosIssueKind::TagConflict => {
                let target = cur_valid
                    .map(ToString::to_string)
                    .or_else(|| tag_pos.first().cloned())
                    .unwrap_or_else(|| {
                        heuristic_pos(&v.term, &v.translation, &cur_lower)
                            .0
                            .to_string()
                    });
                (
                    target,
                    format!(
                        "词性 `{}` 与标签 {:?} 存在冲突，建议核对统一",
                        if cur_trimmed.is_empty() { "(空)" } else { cur_trimmed },
                        tag_pos
                    ),
                )
            }
        };

        out.push(PosSuggestion {
            word_id: v.id.clone(),
            term: v.term.clone(),
            current_pos: cur_raw.to_string(),
            suggested_pos: suggested,
            reason,
            issue_kind: kind,
            conflicting_tags: if kind == PosIssueKind::TagConflict {
                tag_pos
            } else {
                Vec::new()
            },
        });
    }
    out
}

/// Pure parser turning an LLM POS alignment JSON reply `{"entries":[{"id":"...","pos":"..."}]}`
/// into a validated batch of `CoursePatch::FieldPatch` entries (strictly enforcing `POS_TAGS` closed set).
pub fn parse_pos_align_llm_reply(reply: &Value, bundle: &CourseBundle) -> Vec<CoursePatch> {
    let Some(entries) = reply.get("entries").and_then(Value::as_array) else {
        return Vec::new();
    };
    let vocab_by_id: BTreeMap<&str, &VocabEntry> =
        bundle.vocab.iter().map(|v| (v.id.as_str(), v)).collect();
    let mut seen = HashSet::new();
    let mut patches = Vec::new();

    for e in entries {
        let Some(wid) = e.get("id").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        let Some(raw_pos) = e.get("pos").and_then(Value::as_str) else {
            continue;
        };
        let Some(pos) = canonical_pos(raw_pos) else {
            continue;
        };
        let Some(vocab) = vocab_by_id.get(wid) else {
            continue;
        };
        if !seen.insert(wid.to_string()) {
            continue;
        }
        let before = vocab
            .extra
            .get("pos")
            .cloned()
            .unwrap_or(Value::Null);
        let after = Value::String(pos.to_string());
        if before == after {
            continue;
        }
        patches.push(CoursePatch::FieldPatch {
            target_kind: "vocab".to_string(),
            target_id: wid.to_string(),
            field: "pos".to_string(),
            before,
            after,
        });
    }
    patches
}

/// Async LLM-backed POS alignment returning a reversible batch of `FieldPatch`es (`resource.align_pos_tags`).
pub async fn run_pos_align_llm(
    client: &AiClient,
    cfg: &AiConfig,
    bundle: &CourseBundle,
) -> Result<Vec<CoursePatch>, String> {
    let issues = run_pos_skill(bundle);
    if issues.is_empty() {
        return Ok(Vec::new());
    }
    let payload: Vec<Value> = issues
        .iter()
        .take(60)
        .map(|s| {
            json!({
                "id": s.word_id,
                "term": s.term,
                "current_pos": s.current_pos,
                "issue": s.issue_kind.as_str(),
                "conflicting_tags": s.conflicting_tags,
            })
        })
        .collect();
    let allowed = POS_TAGS.join(", ");
    let lang = if bundle.index.language.trim().is_empty() {
        "tr"
    } else {
        bundle.index.language.as_str()
    };
    let sys = "You assign a single canonical part-of-speech tag to each given vocabulary entry. Output ONLY valid JSON, no prose, no markdown fences.";
    let user = format!(
        "你是语言课程词性（POS）标注专家（目标语言：{lang}）。\n\
         下列词条存在词性缺失/非法/与标签冲突，请为每条返回单一规范词性。\n\
         允许的 POS 闭集：{allowed}。\n\
         仅输出 JSON：{{\"entries\":[{{\"id\":\"...\",\"pos\":\"...\"}}]}}，不要修改 id。\n\n{}",
        serde_json::to_string(&json!({ "entries": payload })).unwrap_or_default()
    );
    let reply = client
        .chat_json(
            cfg,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            None,
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(parse_pos_align_llm_reply(&reply, bundle))
}

// ── 5. Term Conflict Arbitration Skill ─────────────────────────────────────

#[derive(Debug, Clone)]
pub struct TermConflictProposal {
    pub term: String,
    pub entries: Vec<(String, String, String)>,
    pub recommendation: String,
}

pub fn run_term_conflict_skill(bundle: &CourseBundle) -> Vec<TermConflictProposal> {
    detect_term_conflicts(bundle)
        .into_iter()
        .map(|c| {
            let entries = vec![
                (
                    format!("vocab:{}", c.vocab_id),
                    c.term.clone(),
                    c.vocab_translation.clone(),
                ),
                (
                    format!("expr:{}", c.expr_id),
                    c.term.clone(),
                    c.expr_translation.clone(),
                ),
            ];
            let rec = format!(
                "词汇 `{}`（「{}」）与表达 `{}`（「{}」）存在同词异译，建议在资源库核对并统一主释义或添加语境说明。",
                c.vocab_id, c.vocab_translation, c.expr_id, c.expr_translation
            );
            TermConflictProposal {
                term: c.term,
                entries,
                recommendation: rec,
            }
        })
        .collect()
}

// ── 6. Zero-LLM Outline -> Unit/Lesson Shell Skill ─────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineDraftUnit {
    pub name: String,
    pub lessons: Vec<String>,
    /// Valid Turna `TemplateType` string per lesson (`intro` / `practice` / `review` /
    /// `listening` / `reading` / `dialogue` / `guide` / `mastery`).
    pub lesson_templates: Vec<String>,
}

const KNOWN_OUTLINE_TEMPLATES: &[&str] = &[
    "intro",
    "practice",
    "review",
    "mastery",
    "listening",
    "reading",
    "dialogue",
    "guide",
];

fn extract_template_tag(raw: &str) -> (String, Option<&'static str>) {
    let trimmed = raw.trim();
    if let Some(open) = trimmed.rfind('[') {
        if trimmed.ends_with(']') && open + 1 < trimmed.len() - 1 {
            let tag_inner = trimmed[open + 1..trimmed.len() - 1]
                .trim()
                .to_ascii_lowercase();
            if let Some(&canonical) = KNOWN_OUTLINE_TEMPLATES.iter().find(|&&t| t == tag_inner) {
                let body = trimmed[..open].trim().to_string();
                return (body, Some(canonical));
            }
        }
    }
    (trimmed.to_string(), None)
}

/// Strip leading numbered marker (`1. `, `1) `, `1、`, `1.1 `, `1.1. `, `1.1) `).
/// Returns `Some((is_sub_number, remainder))`.
fn strip_numbered_prefix(s: &str) -> Option<(bool, &str)> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 {
        return None;
    }
    let mut has_sub = false;
    while i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
        has_sub = true;
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
    }
    let rest = &s[i..];
    if has_sub {
        // Accept `1.1 Title`, `1.1. Title`, `1.1) Title`, `1.1、Title`
        let after_punct = rest
            .strip_prefix('.')
            .or_else(|| rest.strip_prefix(')'))
            .or_else(|| rest.strip_prefix('、'))
            .unwrap_or(rest);
        if after_punct.starts_with([' ', '\t']) {
            return Some((true, after_punct.trim()));
        }
        return None;
    }
    // Single number: require explicit separator `.`, `)`, or `、`
    if let Some(after) = rest.strip_prefix('、') {
        let trimmed = after.trim();
        if !trimmed.is_empty() {
            return Some((false, trimmed));
        }
    }
    if let Some(after) = rest.strip_prefix('.').or_else(|| rest.strip_prefix(')')) {
        if after.starts_with([' ', '\t']) {
            return Some((false, after.trim()));
        }
    }
    None
}

fn is_bullet_prefix(s: &str) -> bool {
    s.starts_with("- ")
        || s.starts_with("* ")
        || s.starts_with("• ")
        || s.starts_with("· ")
}

fn strip_bullet_prefix(s: &str) -> &str {
    s.strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .or_else(|| s.strip_prefix("• "))
        .or_else(|| s.strip_prefix("· "))
        .unwrap_or(s)
        .trim()
}

/// Detect whether single-`#` lines are used as Markdown H1 unit headings (e.g. `# Unit\n- Lesson`)
/// rather than `#` comment lines.
fn uses_h1_as_unit_headings(text: &str) -> bool {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let has_h1_space = lines.iter().any(|l| l.trim().starts_with("# "));
    if !has_h1_space {
        return false;
    }
    let has_h2_or_h3 = lines
        .iter()
        .any(|l| l.trim().starts_with("## ") || l.trim().starts_with("### "));
    let has_indented = lines
        .iter()
        .any(|l| l.starts_with("  ") || l.starts_with('\t'));
    let has_numbered = lines
        .iter()
        .any(|l| strip_numbered_prefix(l.trim()).is_some());
    if has_h2_or_h3 || has_indented || has_numbered {
        return false;
    }
    lines.windows(2).any(|w| {
        let a = w[0].trim();
        let b = w[1].trim();
        a.starts_with("# ") && is_bullet_prefix(b)
    })
}

/// Parse indented, markdown, or numbered multi-level outline text into Units and Lessons (zero LLM).
///
/// Supports:
/// - `#` comment lines (ignored unless the entire outline is pure Markdown `# Unit\n- Lesson`)
/// - Numbered outlines (`1. 单元` / `1.1 课时` / `1) 单元` / `1.2) 课时`)
/// - Indented bullets (`- 单元\n  - 课时`) and Markdown headings (`## 单元\n### 课时`)
/// - Inline `[template]` tags (`[intro]`, `[practice]`, `[review]`, `[listening]`,
///   `[reading]`, `[dialogue]`, `[guide]`, `[mastery]`), defaulting to `"intro"`.
pub fn parse_outline_text(text: &str) -> Vec<OutlineDraftUnit> {
    let mut units: Vec<OutlineDraftUnit> = Vec::new();
    let mut unit_default_templates: Vec<&'static str> = Vec::new();
    let mut in_heading_unit = false;
    let h1_is_unit = uses_h1_as_unit_headings(text);

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }

        // Ignore `#` comment lines (always ignore `#comment` without space, or `# ...` when not H1 outline)
        if trimmed.starts_with('#')
            && !trimmed.starts_with("## ")
            && !trimmed.starts_with("### ")
            && !(h1_is_unit && trimmed.starts_with("# "))
        {
            continue;
        }

        let indent = raw_line
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .map(|c| if c == '\t' { 2 } else { 1 })
            .sum::<usize>();

        let is_h3 = trimmed.starts_with("### ");
        let is_explicit_heading =
            trimmed.starts_with("## ") || (h1_is_unit && trimmed.starts_with("# "));
        let numbered = strip_numbered_prefix(trimmed);
        let is_bullet = is_bullet_prefix(trimmed);

        let (is_lesson_line, raw_title) = if is_h3 {
            (true, trimmed.trim_start_matches('#').trim())
        } else if is_explicit_heading {
            (false, trimmed.trim_start_matches('#').trim())
        } else if let Some((is_sub, rest)) = numbered {
            let lesson = is_sub || indent >= 2 || (in_heading_unit && !units.is_empty());
            (lesson, rest)
        } else if is_bullet {
            let lesson = indent >= 2 || in_heading_unit;
            (lesson, strip_bullet_prefix(trimmed))
        } else {
            (indent >= 2, trimmed)
        };

        let (clean_title, explicit_tmpl) = extract_template_tag(raw_title);
        if clean_title.is_empty() {
            continue;
        }

        if is_lesson_line {
            if units.is_empty() {
                units.push(OutlineDraftUnit {
                    name: "新单元 1".to_string(),
                    lessons: Vec::new(),
                    lesson_templates: Vec::new(),
                });
                unit_default_templates.push("intro");
            }
            let default_t = *unit_default_templates.last().unwrap_or(&"intro");
            let chosen = explicit_tmpl.unwrap_or(default_t);
            let last_u = units.last_mut().unwrap();
            last_u.lessons.push(clean_title);
            last_u.lesson_templates.push(chosen.to_string());
        } else {
            in_heading_unit = is_explicit_heading;
            units.push(OutlineDraftUnit {
                name: clean_title,
                lessons: Vec::new(),
                lesson_templates: Vec::new(),
            });
            unit_default_templates.push(explicit_tmpl.unwrap_or("intro"));
        }
    }
    units
}

fn outline_template_type(tag: &str) -> TemplateType {
    match tag.trim().to_ascii_lowercase().as_str() {
        "guide" => TemplateType::Guide,
        "practice" => TemplateType::Practice,
        "review" => TemplateType::Review,
        "listening" => TemplateType::Listening,
        "dialogue" => TemplateType::Dialogue,
        "reading" => TemplateType::Reading,
        "mastery" => TemplateType::Mastery,
        _ => TemplateType::Intro,
    }
}

/// Deterministically append parsed outline Units/Lessons directly onto `sec`.
pub(crate) fn apply_outline_to_section_in_place(
    sec: &mut Section,
    outline_text: &str,
) -> Result<(usize, usize), String> {
    let parsed = parse_outline_text(outline_text);
    if parsed.is_empty() {
        return Err(
            "未能从大纲文本中解析出单元或课时，请使用缩进列表、数字序号或 Markdown 标题"
                .to_string(),
        );
    }
    let mut added_units = 0usize;
    let mut added_lessons = 0usize;

    for du in parsed {
        let uid = CourseBundle::next_short_id("u");
        let mut lessons = Vec::with_capacity(du.lessons.len());
        for (idx, lname) in du.lessons.into_iter().enumerate() {
            let lid = CourseBundle::next_short_id("l");
            let tmpl_str = du
                .lesson_templates
                .get(idx)
                .map(String::as_str)
                .unwrap_or("intro");
            let tmpl = outline_template_type(tmpl_str);
            lessons.push(Lesson {
                id: lid,
                name: lname,
                lesson_type: Some(tmpl.default_lesson_type().to_string()),
                template: Some(tmpl.as_str().to_string()),
                content: tmpl.default_content(),
                ..Lesson::default()
            });
            added_lessons += 1;
        }
        sec.units.push(Unit {
            id: uid,
            name: du.name,
            lessons,
            ..Unit::default()
        });
        added_units += 1;
    }

    Ok((added_units, added_lessons))
}

/// Deterministically create valid Unit/Lesson shells in `section_id` from outline text (Undo-able).
/// Never assigns invalid `"standard"` template; always initializes canonical `TemplateType` +
/// `default_lesson_type()` + `default_content()`.
pub fn apply_outline_to_section(
    store: &mut CourseStore,
    section_id: &str,
    outline_text: &str,
) -> Result<(usize, usize), String> {
    let parsed = parse_outline_text(outline_text);
    if parsed.is_empty() {
        return Err(
            "未能从大纲文本中解析出单元或课时，请使用缩进列表、数字序号或 Markdown 标题"
                .to_string(),
        );
    }
    let sec_idx = store
        .bundle
        .sections
        .iter()
        .position(|s| s.id == section_id)
        .ok_or_else(|| format!("未找到章节 {section_id}"))?;

    store.push_undo();
    let mut added_units = 0usize;
    let mut added_lessons = 0usize;
    let sec = &mut store.bundle.sections[sec_idx];

    for du in parsed {
        let uid = CourseBundle::next_short_id("u");
        let mut lessons = Vec::with_capacity(du.lessons.len());
        for (idx, lname) in du.lessons.into_iter().enumerate() {
            let lid = CourseBundle::next_short_id("l");
            let tmpl_str = du
                .lesson_templates
                .get(idx)
                .map(String::as_str)
                .unwrap_or("intro");
            let tmpl = outline_template_type(tmpl_str);
            lessons.push(Lesson {
                id: lid,
                name: lname,
                lesson_type: Some(tmpl.default_lesson_type().to_string()),
                template: Some(tmpl.as_str().to_string()),
                content: tmpl.default_content(),
                ..Lesson::default()
            });
            added_lessons += 1;
        }
        sec.units.push(Unit {
            id: uid,
            name: du.name,
            lessons,
            ..Unit::default()
        });
        added_units += 1;
    }

    Ok((added_units, added_lessons))
}

// ── 7. Git Summary, Commit Message & AI Diff Skills ────────────────────────

pub fn run_git_skill_summary(repo_dir: &Path) -> String {
    let repo = turna_git::GitRepo::new(repo_dir);
    if !repo.is_git_repo() {
        return format!("目录 `{}` 不是 Git 仓库。", repo_dir.display());
    }
    let branch = repo.current_branch().unwrap_or_else(|_| "HEAD".to_string());
    let (ahead, behind) = repo.ahead_behind();
    let status_text = repo.status_short().unwrap_or_default();
    let files: Vec<String> = status_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| l.chars().skip(3).collect::<String>().trim().to_string())
        .collect();
    let suggested = suggest_commit_message(&files);
    format!(
        "🔀 Git 仓库摘要（{}）：分支 `{}` · ↑{} / ↓{} · 变更 {} 个文件\n建议提交信息：`{}`",
        repo_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("repo"),
        branch,
        ahead,
        behind,
        files.len(),
        suggested
    )
}

pub fn suggest_commit_message(changed_paths: &[String]) -> String {
    if changed_paths.is_empty() {
        return "chore(course): clean working tree".to_string();
    }
    let has_sections = changed_paths.iter().any(|p| p.contains("sections/"));
    let has_resources = changed_paths
        .iter()
        .any(|p| p.contains("vocab") || p.contains("expressions") || p.contains("grammar"));
    let has_media = changed_paths
        .iter()
        .any(|p| p.contains("media") || p.contains("audio"));

    let mut scopes = Vec::new();
    if has_sections {
        scopes.push("sections");
    }
    if has_resources {
        scopes.push("resources");
    }
    if has_media {
        scopes.push("media");
    }
    if scopes.is_empty() {
        scopes.push("course");
    }
    format!(
        "content({}): update {} file(s)",
        scopes.join("+"),
        changed_paths.len()
    )
}

fn truncate_diff_text(diff: &str, max_chars: usize) -> String {
    let total = diff.chars().count();
    if total <= max_chars {
        return diff.to_string();
    }
    let half = max_chars / 2;
    let head: String = diff.chars().take(half).collect();
    let tail: String = diff.chars().skip(total.saturating_sub(half)).collect();
    format!("{head}\n\n…（已截断，原 {total} 字符）…\n\n{tail}")
}

/// Gather `git diff HEAD` (falling back to unstaged `git diff` / `status --short`) for AI Git skills.
pub fn gather_git_diff(repo_dir: &Path, max_chars: usize) -> Result<String, String> {
    let repo = turna_git::GitRepo::new(repo_dir);
    if !repo.is_git_repo() {
        return Err(format!("目录 `{}` 不是 Git 仓库", repo_dir.display()));
    }
    let diff = repo
        .run(&["diff", "HEAD"])
        .or_else(|_| repo.run(&["diff"]))
        .map_err(|e| format!("读取 git diff 失败: {e}"))?;
    if !diff.trim().is_empty() {
        return Ok(truncate_diff_text(&diff, max_chars));
    }
    let status = repo.status_short().unwrap_or_default();
    if status.trim().is_empty() {
        return Err("工作树无改动".to_string());
    }
    Ok(truncate_diff_text(
        &format!("(未跟踪或暂存文件摘要)\n{status}"),
        max_chars,
    ))
}

/// AI-generated Conventional Commit message + Chinese body from `git diff HEAD` (`git.commit_message`).
pub async fn ai_generate_commit_message(
    client: &AiClient,
    cfg: &AiConfig,
    repo_dir: &Path,
) -> Result<String, String> {
    const COMMIT_DIFF_MAX_CHARS: usize = 12_000;
    let diff = gather_git_diff(repo_dir, COMMIT_DIFF_MAX_CHARS)?;
    let sys = "你是提交信息生成器。基于给定的 git diff，生成一条符合 Conventional Commits 规范的提交信息：\
               首行形如 `type(scope): 简述`（type ∈ feat/fix/content/refactor/docs/chore/test/perf），\
               空一行后附一段简短中文 body 说明修改动机与影响范围。只输出提交信息文本，不要额外解释。";
    let user = format!("git diff HEAD:\n\n{diff}");
    client
        .chat_stream(
            cfg,
            ModelRole::Chat,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            |_| {},
        )
        .await
        .map(|s| s.trim().to_string())
        .map_err(|e| e.to_string())
}

/// AI natural-language explanation of working-tree `git diff HEAD` (`git.explain_diff`).
pub async fn ai_explain_git_diff(
    client: &AiClient,
    cfg: &AiConfig,
    repo_dir: &Path,
) -> Result<String, String> {
    const EXPLAIN_DIFF_MAX_CHARS: usize = 16_000;
    let diff = gather_git_diff(repo_dir, EXPLAIN_DIFF_MAX_CHARS)?;
    let sys = "你是课程与代码改动审阅助手。基于给定的 git diff，用自然流畅的中文分点简述：\
               1. 改动意图；2. 涉及范围（章节/词库/代码）；3. 潜在影响或注意事项。不要逐行复述 diff。";
    let user = format!("git diff HEAD:\n\n{diff}");
    client
        .chat_stream(
            cfg,
            ModelRole::Chat,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            |_| {},
        )
        .await
        .map(|s| s.trim().to_string())
        .map_err(|e| e.to_string())
}

// ── 8. SaveBrief & PublishBrief ────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_save_brief_from_counts(
    section_count: usize,
    lesson_count: usize,
    vocab_count: usize,
    grammar_count: usize,
    auto_changes: usize,
    err_cnt: usize,
    warn_cnt: usize,
    empty_lessons: usize,
    placeholder_count: usize,
) -> String {
    let mut parts = vec![format!(
        "💾 SaveBrief：{} 章 / {} 课 / {} 词 / {} 语法",
        section_count, lesson_count, vocab_count, grammar_count
    )];
    if auto_changes > 0 {
        parts.push(format!("自动卫生规范 {auto_changes} 处"));
    }
    if err_cnt > 0 || warn_cnt > 0 {
        parts.push(format!("校验 {err_cnt} 错 / {warn_cnt} 警"));
    } else {
        parts.push("校验 0 问题".to_string());
    }
    if empty_lessons > 0 {
        parts.push(format!("仍有 {empty_lessons} 节空课待填充"));
    }
    if placeholder_count > 0 {
        parts.push(format!("待补 {placeholder_count} 处"));
    }
    parts.join(" · ")
}

pub fn build_save_brief(store: &CourseStore, auto_changes: usize) -> String {
    let mut err_cnt = 0usize;
    let mut warn_cnt = 0usize;
    for p in &store.last_problems {
        match p.level {
            ProblemLevel::Error => err_cnt += 1,
            ProblemLevel::Warning => warn_cnt += 1,
        }
    }
    let mut lesson_count = 0usize;
    let mut empty_lessons = 0usize;
    for s in &store.bundle.sections {
        for u in &s.units {
            lesson_count += u.lessons.len();
            for l in &u.lessons {
                if l.is_empty() {
                    empty_lessons += 1;
                }
            }
        }
    }
    let (placeholder_count, _) = count_bundle_hygiene_signals(&store.bundle);

    build_save_brief_from_counts(
        store.bundle.sections.len(),
        lesson_count,
        store.bundle.vocab.len(),
        store.bundle.grammar_points.len(),
        auto_changes,
        err_cnt,
        warn_cnt,
        empty_lessons,
        placeholder_count,
    )
}

pub fn build_publish_brief(store: &CourseStore) -> String {
    let errs = store
        .last_problems
        .iter()
        .filter(|p| p.level == ProblemLevel::Error)
        .count();
    let findings = audit_course(&store.bundle, 100);
    let empty = findings.iter().filter(|f| f.kind == "empty_lesson").count();
    let audio_gaps = findings
        .iter()
        .filter(|f| f.kind == "listening_audio_gap")
        .count();
    let conflicts = detect_term_conflicts(&store.bundle).len();
    let ready = errs == 0 && empty == 0;
    let course_label = store
        .bundle
        .index
        .extra
        .get("title")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(store.bundle.index.language.as_str());
    format!(
        "🚀 PublishBrief（{}）：版本 v{} · 阻断错误 {} · 空课 {} · 听力音频缺口 {} · 词义冲突 {} → {}",
        course_label,
        store.bundle.index.version,
        errs,
        empty,
        audio_gaps,
        conflicts,
        if ready {
            "具备定稿发布条件"
        } else {
            "建议先清零阻断错误与空课后再发布"
        }
    )
}

// ── 9. Resource Stub Fill & Batch Polish Skills ────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceStubEntry {
    /// `"vocab"` | `"expression"` | `"grammar"`
    pub kind: String,
    pub id: String,
    pub term: String,
    pub translation: String,
    pub pronunciation: String,
    pub pos: String,
    pub has_stub_tag: bool,
    pub has_placeholder: bool,
}

/// Scan ALL 3 global resource tables (`vocab`, `expressions`, `grammar_points`) for entries
/// tagged `needs-review`/`needs_review`/`auto-fix` OR containing empty/`[待补]` translations/explanations.
pub fn select_resource_stubs(bundle: &CourseBundle) -> Vec<ResourceStubEntry> {
    let mut out = Vec::new();
    for v in &bundle.vocab {
        let has_stub_tag = v.tags.iter().any(|t| is_stub_tag_str(t));
        let has_placeholder = v.translation.trim().is_empty()
            || v.translation.contains("[待补]")
            || v.term.contains("[待补]");
        if has_stub_tag || has_placeholder {
            out.push(ResourceStubEntry {
                kind: "vocab".to_string(),
                id: v.id.clone(),
                term: v.term.clone(),
                translation: v.translation.clone(),
                pronunciation: v.pronunciation.clone().unwrap_or_default(),
                pos: v
                    .extra
                    .get("pos")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                has_stub_tag,
                has_placeholder,
            });
        }
    }
    for e in &bundle.expressions {
        let has_stub_tag = e.tags.iter().any(|t| is_stub_tag_str(t));
        let has_placeholder = e.translation.trim().is_empty()
            || e.translation.contains("[待补]")
            || e.term.contains("[待补]");
        if has_stub_tag || has_placeholder {
            out.push(ResourceStubEntry {
                kind: "expression".to_string(),
                id: e.id.clone(),
                term: e.term.clone(),
                translation: e.translation.clone(),
                pronunciation: e.pronunciation.clone().unwrap_or_default(),
                pos: String::new(),
                has_stub_tag,
                has_placeholder,
            });
        }
    }
    for g in &bundle.grammar_points {
        let has_stub_tag = g
            .extra
            .get("tags")
            .and_then(Value::as_array)
            .is_some_and(|arr| arr.iter().filter_map(Value::as_str).any(is_stub_tag_str));
        let has_placeholder = g.explanation.trim().is_empty()
            || g.explanation.contains("[待补]")
            || g.title.contains("[待补]");
        if has_stub_tag || has_placeholder {
            out.push(ResourceStubEntry {
                kind: "grammar".to_string(),
                id: g.id.clone(),
                term: g.title.clone(),
                translation: g.explanation.clone(),
                pronunciation: String::new(),
                pos: String::new(),
                has_stub_tag,
                has_placeholder,
            });
        }
    }
    out
}

/// Build reversible `CoursePatch::FieldPatch` updates from an LLM stub-fill / batch-polish reply
/// `{"entries":[{"id":"...","field":"...","value":"..."}]}`, automatically stripping `needs-review`
/// and `auto-fix` tags from every touched entry when `strip_stub_tags` is true.
pub fn build_stub_fill_patches(
    bundle: &CourseBundle,
    reply: &Value,
    allowed_ids: &[String],
) -> Vec<CoursePatch> {
    build_resource_patches_internal(bundle, None, reply, allowed_ids, true)
}

/// Pure parser for `resource.batch_polish` LLM replies (closed-set field whitelist, never strips user tags).
pub fn parse_batch_polish_patches(
    bundle: &CourseBundle,
    table: &str,
    reply: &Value,
    allowed_ids: &[String],
) -> Vec<CoursePatch> {
    build_resource_patches_internal(bundle, Some(table), reply, allowed_ids, false)
}

fn build_resource_patches_internal(
    bundle: &CourseBundle,
    table_filter: Option<&str>,
    reply: &Value,
    allowed_ids: &[String],
    strip_stub_tags: bool,
) -> Vec<CoursePatch> {
    let Some(entries) = reply.get("entries").and_then(Value::as_array) else {
        return Vec::new();
    };
    let allow_set: HashSet<&str> = allowed_ids.iter().map(String::as_str).collect();
    let table_norm = table_filter.map(|t| match t.trim().to_ascii_lowercase().as_str() {
        "expressions" | "expression" => "expression",
        "grammar" | "grammar_points" | "grammar_point" => "grammar",
        _ => "vocab",
    });

    let mut vocab_idx: HashMap<&str, usize> = HashMap::new();
    if table_norm.is_none() || table_norm == Some("vocab") {
        vocab_idx.reserve(bundle.vocab.len());
        for (i, v) in bundle.vocab.iter().enumerate() {
            vocab_idx.entry(v.id.as_str()).or_insert(i);
        }
    }
    let mut expr_idx: HashMap<&str, usize> = HashMap::new();
    if table_norm.is_none() || table_norm == Some("expression") {
        expr_idx.reserve(bundle.expressions.len());
        for (i, ex) in bundle.expressions.iter().enumerate() {
            expr_idx.entry(ex.id.as_str()).or_insert(i);
        }
    }
    let mut grammar_idx: HashMap<&str, usize> = HashMap::new();
    if table_norm.is_none() || table_norm == Some("grammar") {
        grammar_idx.reserve(bundle.grammar_points.len());
        for (i, gp) in bundle.grammar_points.iter().enumerate() {
            grammar_idx.entry(gp.id.as_str()).or_insert(i);
        }
    }

    let mut patches = Vec::new();
    let mut touched_vocab: HashSet<String> = HashSet::new();
    let mut touched_expr: HashSet<String> = HashSet::new();
    let mut touched_grammar: HashSet<String> = HashSet::new();

    for e in entries {
        let Some(rid) = e.get("id").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if rid.is_empty() || (!allow_set.is_empty() && !allow_set.contains(rid)) {
            continue;
        }
        let Some(field) = e.get("field").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        let raw_val = match e.get("value") {
            Some(Value::String(s)) => s.trim().to_string(),
            Some(v) if !v.is_null() => v.to_string().trim().to_string(),
            _ => String::new(),
        };
        if raw_val.is_empty() {
            continue;
        }
        let clipped: String = raw_val.chars().take(500).collect();

        if table_norm.is_none() || table_norm == Some("vocab") {
            if let Some(&idx) = vocab_idx.get(rid) {
                let v = &bundle.vocab[idx];
                if !matches!(field, "translation" | "pronunciation" | "pos") {
                    continue;
                }
                let final_val = if field == "pos" {
                    let Some(norm_pos) = canonical_pos(&clipped) else {
                        continue;
                    };
                    norm_pos.to_string()
                } else {
                    clipped.clone()
                };
                let before = match field {
                    "translation" => Value::String(v.translation.clone()),
                    "pronunciation" => v
                        .pronunciation
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                    "pos" => v.extra.get("pos").cloned().unwrap_or(Value::Null),
                    _ => unreachable!(),
                };
                let after = Value::String(final_val);
                if before != after {
                    patches.push(CoursePatch::FieldPatch {
                        target_kind: "vocab".to_string(),
                        target_id: rid.to_string(),
                        field: field.to_string(),
                        before,
                        after,
                    });
                    touched_vocab.insert(rid.to_string());
                }
                continue;
            }
        }

        if table_norm.is_none() || table_norm == Some("expression") {
            if let Some(&idx) = expr_idx.get(rid) {
                let ex = &bundle.expressions[idx];
                if !matches!(field, "translation" | "pronunciation") {
                    continue;
                }
                let before = match field {
                    "translation" => Value::String(ex.translation.clone()),
                    "pronunciation" => ex
                        .pronunciation
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                    _ => unreachable!(),
                };
                let after = Value::String(clipped.clone());
                if before != after {
                    patches.push(CoursePatch::FieldPatch {
                        target_kind: "expression".to_string(),
                        target_id: rid.to_string(),
                        field: field.to_string(),
                        before,
                        after,
                    });
                    touched_expr.insert(rid.to_string());
                }
                continue;
            }
        }

        if table_norm.is_none() || table_norm == Some("grammar") {
            if let Some(&idx) = grammar_idx.get(rid) {
                let gp = &bundle.grammar_points[idx];
                if !matches!(field, "explanation" | "title") {
                    continue;
                }
                let before = match field {
                    "explanation" => Value::String(gp.explanation.clone()),
                    "title" => Value::String(gp.title.clone()),
                    _ => unreachable!(),
                };
                let after = Value::String(clipped.clone());
                if before != after {
                    patches.push(CoursePatch::FieldPatch {
                        target_kind: "grammar".to_string(),
                        target_id: rid.to_string(),
                        field: field.to_string(),
                        before,
                        after,
                    });
                    touched_grammar.insert(rid.to_string());
                }
            }
        }
    }

    if strip_stub_tags {
        for vid in touched_vocab {
            if let Some(&idx) = vocab_idx.get(vid.as_str()) {
                let v = &bundle.vocab[idx];
                let kept: Vec<String> = v
                    .tags
                    .iter()
                    .filter(|t| !is_stub_tag_str(t))
                    .cloned()
                    .collect();
                if kept.len() != v.tags.len() {
                    patches.push(CoursePatch::FieldPatch {
                        target_kind: "vocab".to_string(),
                        target_id: vid,
                        field: "tags".to_string(),
                        before: json!(v.tags),
                        after: json!(kept),
                    });
                }
            }
        }
        for eid in touched_expr {
            if let Some(&idx) = expr_idx.get(eid.as_str()) {
                let ex = &bundle.expressions[idx];
                let kept: Vec<String> = ex
                    .tags
                    .iter()
                    .filter(|t| !is_stub_tag_str(t))
                    .cloned()
                    .collect();
                if kept.len() != ex.tags.len() {
                    patches.push(CoursePatch::FieldPatch {
                        target_kind: "expression".to_string(),
                        target_id: eid,
                        field: "tags".to_string(),
                        before: json!(ex.tags),
                        after: json!(kept),
                    });
                }
            }
        }
        for gid in touched_grammar {
            if let Some(&idx) = grammar_idx.get(gid.as_str()) {
                let gp = &bundle.grammar_points[idx];
                if let Some(arr) = gp.extra.get("tags").and_then(Value::as_array) {
                    let kept: Vec<Value> = arr
                        .iter()
                        .filter(|v| v.as_str().is_none_or(|s| !is_stub_tag_str(s)))
                        .cloned()
                        .collect();
                    if kept.len() != arr.len() {
                        patches.push(CoursePatch::FieldPatch {
                            target_kind: "grammar".to_string(),
                            target_id: gid,
                            field: "tags".to_string(),
                            before: Value::Array(arr.clone()),
                            after: Value::Array(kept),
                        });
                    }
                }
            }
        }
    }

    patches
}

/// Async AI skill: batch-fill resource stubs (`resource.fill_stubs` / `resource.fill_stubs_batch`),
/// returning reversible `FieldPatch`es that populate missing translations/pronunciations/POS/explanations
/// AND strip `needs-review` / `auto-fix` tags!
pub async fn ai_fill_resource_stubs_batch(
    client: &AiClient,
    cfg: &AiConfig,
    bundle: &CourseBundle,
    ids: &[String],
) -> Result<Vec<CoursePatch>, String> {
    let filter: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let stubs: Vec<ResourceStubEntry> = select_resource_stubs(bundle)
        .into_iter()
        .filter(|s| filter.is_empty() || filter.contains(s.id.as_str()))
        .take(40)
        .collect();
    if stubs.is_empty() {
        return Ok(Vec::new());
    }
    let allowed_ids: Vec<String> = stubs.iter().map(|s| s.id.clone()).collect();
    let lang = if bundle.index.language.trim().is_empty() {
        "tr"
    } else {
        bundle.index.language.as_str()
    };
    let sys = "You complete stubbed language-course resource entries. Output ONLY valid JSON, no prose, no markdown fences.";
    let user = format!(
        "你是语言课程资源补全专家（目标语言：{lang}，释义语言：中文）。\n\
         下列词条/表达/语法点为待补或 needs-review，请补全缺失或待补字段：\n\
         - vocab 允许字段：translation, pronunciation, pos（pos 必须取自 {}）\n\
         - expression 允许字段：translation, pronunciation\n\
         - grammar 允许字段：explanation\n\
         严禁修改 id 或 term；严禁保留 `[待补]`。\n\
         仅输出 JSON：{{\"entries\":[{{\"id\":\"...\",\"field\":\"...\",\"value\":\"...\"}}]}}\n\n{}",
        POS_TAGS.join(", "),
        serde_json::to_string(&json!({ "entries": stubs })).unwrap_or_default()
    );
    let reply = client
        .chat_json(
            cfg,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            None,
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(build_stub_fill_patches(bundle, &reply, &allowed_ids))
}

/// Async AI skill: batch-polish selected resource entries (`resource.batch_polish`),
/// returning reversible `FieldPatch`es strictly within the field whitelist.
pub async fn ai_batch_polish_resources(
    client: &AiClient,
    cfg: &AiConfig,
    bundle: &CourseBundle,
    table: &str,
    ids: &[String],
) -> Result<Vec<CoursePatch>, String> {
    let id_set: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let table_norm = match table.trim().to_ascii_lowercase().as_str() {
        "expressions" | "expression" => "expression",
        "grammar" | "grammar_points" | "grammar_point" => "grammar",
        _ => "vocab",
    };

    let mut payload = Vec::new();
    let mut allowed_ids = Vec::new();
    match table_norm {
        "vocab" => {
            for v in bundle
                .vocab
                .iter()
                .filter(|v| id_set.is_empty() || id_set.contains(v.id.as_str()))
                .take(40)
            {
                allowed_ids.push(v.id.clone());
                payload.push(json!({
                    "id": v.id,
                    "kind": "vocab",
                    "term": v.term,
                    "translation": v.translation,
                    "pronunciation": v.pronunciation.as_deref().unwrap_or(""),
                    "pos": v.extra.get("pos").and_then(Value::as_str).unwrap_or(""),
                }));
            }
        }
        "expression" => {
            for e in bundle
                .expressions
                .iter()
                .filter(|e| id_set.is_empty() || id_set.contains(e.id.as_str()))
                .take(40)
            {
                allowed_ids.push(e.id.clone());
                payload.push(json!({
                    "id": e.id,
                    "kind": "expression",
                    "term": e.term,
                    "translation": e.translation,
                    "pronunciation": e.pronunciation.as_deref().unwrap_or(""),
                }));
            }
        }
        _ => {
            for g in bundle
                .grammar_points
                .iter()
                .filter(|g| id_set.is_empty() || id_set.contains(g.id.as_str()))
                .take(40)
            {
                allowed_ids.push(g.id.clone());
                payload.push(json!({
                    "id": g.id,
                    "kind": "grammar",
                    "title": g.title,
                    "explanation": g.explanation,
                }));
            }
        }
    }
    if payload.is_empty() {
        return Ok(Vec::new());
    }
    let lang = if bundle.index.language.trim().is_empty() {
        "tr"
    } else {
        bundle.index.language.as_str()
    };
    let sys = "You polish selected language-course resource entries. Output ONLY valid JSON, no prose, no markdown fences.";
    let user = format!(
        "你是语言课程资源批量润色专家（目标语言：{lang}，释义语言：中文）。\n\
         请润色下列 `{table_norm}` 词条（仅输出需改进的字段；严禁改 id / term；pos 必须取自 {}）：\n\
         仅输出 JSON：{{\"entries\":[{{\"id\":\"...\",\"field\":\"...\",\"value\":\"...\"}}]}}\n\n{}",
        POS_TAGS.join(", "),
        serde_json::to_string(&json!({ "entries": payload })).unwrap_or_default()
    );
    let reply = client
        .chat_json(
            cfg,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            None,
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(parse_batch_polish_patches(
        bundle,
        table_norm,
        &reply,
        &allowed_ids,
    ))
}

// ── 10. Listening, Regeneration, Balance, Spiral, Reading & Item Skills ────

fn preserve_section_structure_ids(original: &Section, updated: &mut Section) {
    updated.id = original.id.clone();
    for (ou, uu) in original.units.iter().zip(updated.units.iter_mut()) {
        if uu.id.trim().is_empty() {
            uu.id = ou.id.clone();
        }
        for (ol, ul) in ou.lessons.iter().zip(uu.lessons.iter_mut()) {
            if ul.id.trim().is_empty() {
                ul.id = ol.id.clone();
            }
        }
    }
}

/// Async AI skill: fill listening gaps (`audioAsset` / `transcript` / missing items) in a Section
/// (`listening.fill_gaps`), strictly preserving immutable section/unit/lesson IDs and never emitting
/// fake `[待补]` placeholders.
pub async fn ai_fill_listening_gaps_skill(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
) -> Result<Section, String> {
    let sys = "你是 Turna 听力教研专家。请补齐给定 Section 中听力课时（listeningPhases）缺失的真实自然目标语 transcript、合理 media/audio/... 音频规划路径与配套听力练习题（listenAndPick / listenOnly）。\
               严格保留原有 section.id、unit.id、lesson.id 与非空 phase id；严禁写入 `[待补]` 占位符；仅输出合法完整 Section JSON。";
    let user = format!(
        "请补齐以下章节中的听力音频配置、真实听力台词（transcript）与缺失听力题项：\n{}",
        serde_json::to_string_pretty(section).unwrap_or_default()
    );
    let val = client
        .chat_json(
            cfg,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            None,
        )
        .await
        .map_err(|e| e.to_string())?;
    let mut parsed: Section =
        serde_json::from_value(val).map_err(|e| format!("解析听力补全结果失败: {e}"))?;
    preserve_section_structure_ids(section, &mut parsed);
    Ok(parsed)
}

/// Async AI skill: fill missing `transcript` fields across listening phases in a Section
/// (`listening.transcript_gap`), keeping existing audio paths and items intact.
pub async fn ai_fill_listening_transcript_gap_skill(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
) -> Result<Section, String> {
    let sys = "你是 Turna 听力文本撰写专家。请为给定 Section 中缺少 `transcript` 的听力阶段（listeningPhases）补全自然地道的目标语听力原文，\
               不要改动已有的 audioAsset 与练习题结构，严格保留 section.id / unit.id / lesson.id / phase id；严禁写入 `[待补]` 占位符；仅输出完整 Section JSON。";
    let user = format!(
        "请补全以下章节中缺失的听力 transcript：\n{}",
        serde_json::to_string_pretty(section).unwrap_or_default()
    );
    let val = client
        .chat_json(
            cfg,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            None,
        )
        .await
        .map_err(|e| e.to_string())?;
    let mut parsed: Section =
        serde_json::from_value(val).map_err(|e| format!("解析听力文本补全结果失败: {e}"))?;
    preserve_section_structure_ids(section, &mut parsed);
    Ok(parsed)
}

/// Async AI skill: regenerate a single Lesson inside `section` (`lesson.regenerate`),
/// returning a reversible `CoursePatch::LessonPatch` with immutable `lesson.id`.
#[allow(clippy::too_many_arguments)]
pub async fn ai_regenerate_lesson_skill(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
    unit_id: &str,
    lesson_id: &str,
    instruction: &str,
    language: &str,
) -> Result<CoursePatch, String> {
    let before = section
        .units
        .iter()
        .find(|u| u.id == unit_id)
        .and_then(|u| u.lessons.iter().find(|l| l.id == lesson_id))
        .ok_or_else(|| format!("未找到目标课时 {unit_id}/{lesson_id}"))?
        .clone();
    let prompt = if instruction.trim().is_empty() {
        format!(
            "请按原课型 `{}` 重新生成本课时的高质量教学内容，严格保留 lesson.id = `{}`。",
            before.template.as_deref().unwrap_or("intro"),
            before.id
        )
    } else {
        instruction.trim().to_string()
    };
    let mut after = ai_edit_lesson(client, cfg, &before, &prompt, language, None)
        .await
        .map_err(|e| e.to_string())?;
    after.id = before.id.clone();
    Ok(CoursePatch::LessonPatch {
        section_id: section.id.clone(),
        unit_id: unit_id.to_string(),
        lesson_id: lesson_id.to_string(),
        before,
        after,
    })
}

/// Async AI skill: regenerate a single Unit inside `section` (`unit.regenerate`),
/// returning a reversible `CoursePatch::SectionPatch`.
pub async fn ai_regenerate_unit_skill(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
    unit_id: &str,
    instruction: &str,
    language: &str,
) -> Result<CoursePatch, String> {
    let prompt = if instruction.trim().is_empty() {
        format!("请重新生成单元 `{unit_id}` 下各课时的完整高质量教学内容，严格保留原有 ID。")
    } else {
        instruction.trim().to_string()
    };
    let mut after =
        regenerate_unit_in_section(client, cfg, section, unit_id, &prompt, language, None)
            .await
            .map_err(|e| e.to_string())?;
    preserve_section_structure_ids(section, &mut after);
    Ok(CoursePatch::SectionPatch {
        section_id: section.id.clone(),
        before: section.clone(),
        after,
    })
}

/// Async AI skill: batch-regenerate multiple `(unit_id, lesson_id)` targets (`lesson.batch_regenerate`),
/// returning a single atomic `CoursePatch::BatchPatch`.
pub async fn ai_batch_regenerate_lessons_skill(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
    targets: &[(String, String)],
    instruction: &str,
    language: &str,
) -> Result<CoursePatch, String> {
    ai_batch_regenerate_lessons_skill_cancellable(
        client,
        cfg,
        section,
        targets,
        instruction,
        language,
        None,
    )
    .await
}

/// Cancellable variant of `ai_batch_regenerate_lessons_skill` honoring an active `AtomicBool`.
#[allow(clippy::too_many_arguments)]
pub async fn ai_batch_regenerate_lessons_skill_cancellable(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
    targets: &[(String, String)],
    instruction: &str,
    language: &str,
    cancel: Option<&AtomicBool>,
) -> Result<CoursePatch, String> {
    let mut patches = Vec::new();
    for (uid, lid) in targets {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err("用户已取消批量课时重生成任务".to_string());
        }
        let before = section
            .units
            .iter()
            .find(|u| u.id == *uid)
            .and_then(|u| u.lessons.iter().find(|l| l.id == *lid))
            .ok_or_else(|| format!("未找到目标课时 {uid}/{lid}"))?
            .clone();
        let prompt = if instruction.trim().is_empty() {
            format!(
                "请按原课型 `{}` 重新生成本课时的高质量教学内容，严格保留 lesson.id = `{}`。",
                before.template.as_deref().unwrap_or("intro"),
                before.id
            )
        } else {
            instruction.trim().to_string()
        };
        let mut after = ai_edit_lesson(client, cfg, &before, &prompt, language, cancel)
            .await
            .map_err(|e| e.to_string())?;
        after.id = before.id.clone();
        patches.push(CoursePatch::LessonPatch {
            section_id: section.id.clone(),
            unit_id: uid.clone(),
            lesson_id: lid.clone(),
            before,
            after,
        });
    }
    Ok(CoursePatch::BatchPatch {
        label: format!("批量重生成 {} 节课时", patches.len()),
        patches,
    })
}

/// Async AI skill: batch-regenerate multiple units in `section` (`unit.batch_regenerate`),
/// returning a single atomic `CoursePatch::SectionPatch`.
pub async fn ai_batch_regenerate_units_skill(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
    unit_ids: &[String],
    instruction: &str,
    language: &str,
) -> Result<CoursePatch, String> {
    ai_batch_regenerate_units_skill_cancellable(
        client,
        cfg,
        section,
        unit_ids,
        instruction,
        language,
        None,
    )
    .await
}

/// Cancellable variant of `ai_batch_regenerate_units_skill` honoring an active `AtomicBool`.
#[allow(clippy::too_many_arguments)]
pub async fn ai_batch_regenerate_units_skill_cancellable(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
    unit_ids: &[String],
    instruction: &str,
    language: &str,
    cancel: Option<&AtomicBool>,
) -> Result<CoursePatch, String> {
    let mut current = section.clone();
    for uid in unit_ids {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err("用户已取消批量单元重生成任务".to_string());
        }
        let prompt = if instruction.trim().is_empty() {
            format!("请重新生成单元 `{uid}` 的完整教学内容，严格保留单元与课时 ID。")
        } else {
            instruction.trim().to_string()
        };
        current =
            regenerate_unit_in_section(client, cfg, &current, uid, &prompt, language, cancel)
                .await
                .map_err(|e| e.to_string())?;
    }
    preserve_section_structure_ids(section, &mut current);
    Ok(CoursePatch::SectionPatch {
        section_id: section.id.clone(),
        before: section.clone(),
        after: current,
    })
}

/// Async AI skill: rebalance a lesson's interaction-type distribution (`lesson.balance`),
/// ensuring diverse interaction types matching CEFR `level` while preserving `lesson.id`.
pub async fn ai_balance_lesson_skill(
    client: &AiClient,
    cfg: &AiConfig,
    lesson: &Lesson,
    level: &str,
) -> Result<Lesson, String> {
    let cur_types = lesson.collect_interaction_types();
    let instr = format!(
        "请调整本课时的题型配比（目标 CEFR 等级：{level}）。当前题型序列为 {:?}。\
         请至少覆盖 3-4 种互补题型（例如 showWord / multipleChoice / fillBlank / reorderSentence / translateSentence），\
         避免连续重复单一题型，保持教学梯度清晰，严格保留 lesson.id = `{}`。",
        cur_types, lesson.id
    );
    let mut updated = ai_edit_lesson(client, cfg, lesson, &instr, level, None)
        .await
        .map_err(|e| e.to_string())?;
    updated.id = lesson.id.clone();
    Ok(updated)
}

/// Async AI skill: weave spiral-review practice items for newly introduced vocabulary across
/// subsequent lessons inside `unit_id` (`unit.spiral_vocab`), preserving section & unit IDs.
pub async fn ai_spiral_vocab_unit_skill(
    client: &AiClient,
    cfg: &AiConfig,
    section: &Section,
    unit_id: &str,
    vocab: &[VocabEntry],
) -> Result<Section, String> {
    let target_unit = section
        .units
        .iter()
        .find(|u| u.id == unit_id)
        .ok_or_else(|| format!("未找到目标单元 {unit_id}"))?;

    let mut intro_word_ids: Vec<String> = Vec::new();
    for l in &target_unit.lessons {
        for it in iter_lesson_interactions(l) {
            if it.get("runtimeType").and_then(Value::as_str) == Some("showWord") {
                if let Some(wid) = it.get("wordId").and_then(Value::as_str) {
                    if !wid.is_empty() && !intro_word_ids.contains(&wid.to_string()) {
                        intro_word_ids.push(wid.to_string());
                    }
                }
            }
        }
    }
    let vocab_summary: Vec<String> = vocab
        .iter()
        .filter(|v| intro_word_ids.is_empty() || intro_word_ids.contains(&v.id))
        .take(25)
        .map(|v| format!("{} ({}: {})", v.id, v.term, v.translation))
        .collect();
    let level = section.level.as_deref().unwrap_or("A1");
    let instr = format!(
        "请为本单元补充词汇螺旋复现（Spiral Review）练习题（等级 {level}）：\
         确保本单元前面新授的核心词在后续非 showWord 课时中至少复现 1-2 次（选择题/填空/组句/翻译）。\
         目标词汇参考：{}。严格保留 unit.id 与既有 lesson.id。",
        vocab_summary.join("、")
    );
    let new_unit = ai_edit_unit(client, cfg, target_unit, &instr, level, None)
        .await
        .map_err(|e| e.to_string())?;
    let mut updated = section.clone();
    if let Some(slot) = updated.units.iter_mut().find(|u| u.id == unit_id) {
        let mut clean_u = new_unit;
        clean_u.id = target_unit.id.clone();
        *slot = clean_u;
    }
    preserve_section_structure_ids(section, &mut updated);
    Ok(updated)
}

/// Async AI skill: generate a graded reading passage (`readingPassage`) and reading comprehension
/// questions grounded in `vocab` at CEFR `level` (`reading.passages_gen`).
pub async fn ai_generate_reading_passage_skill(
    client: &AiClient,
    cfg: &AiConfig,
    lesson: &Lesson,
    level: &str,
    vocab: &[VocabEntry],
) -> Result<Lesson, String> {
    let vocab_list: Vec<String> = vocab
        .iter()
        .take(30)
        .map(|v| format!("{}={}({})", v.id, v.term, v.translation))
        .collect();
    let instr = format!(
        "请将本阅读课补全为完整的 Turna `reading` 模板课时（CEFR 等级：{level}）：\n\
         1. 在 `content.readingPassage` 生成 `title`、2-3 段自然的目标语 `paragraphs`、`difficulty`、`linkedWordIds` 与 `wordFormMap`；\n\
         2. 在 `content.stages[0].items` 生成 3-4 道配套阅读理解题（readingMcq / readingTrueFalse / readingShortAnswer）；\n\
         3. 尽量复用以下课程词库词条：{}；\n\
         4. 严格保留 lesson.id = `{}` 与 template = \"reading\"。",
        vocab_list.join("，"),
        lesson.id
    );
    let mut updated = ai_edit_lesson(client, cfg, lesson, &instr, level, None)
        .await
        .map_err(|e| e.to_string())?;
    updated.id = lesson.id.clone();
    updated.template = Some("reading".to_string());
    updated.lesson_type = Some("reading".to_string());
    Ok(updated)
}

/// Deterministic batch template switch (`lesson.batch_set_template`) executed as a SINGLE Undo step.
/// `targets` is a slice of `(section_id, unit_id, lesson_id)`.
pub fn batch_set_lesson_template(
    store: &mut CourseStore,
    targets: &[(String, String, String)],
    new_template: TemplateType,
) -> Result<usize, String> {
    if targets.is_empty() {
        return Ok(0);
    }
    let mut candidate = store.bundle.clone();
    let mut changed = 0usize;

    for (sid, uid, lid) in targets {
        let Some(lesson) = candidate
            .sections
            .iter_mut()
            .find(|s| s.id == *sid)
            .and_then(|s| s.units.iter_mut().find(|u| u.id == *uid))
            .and_then(|u| u.lessons.iter_mut().find(|l| l.id == *lid))
        else {
            return Err(format!("未找到目标课时 {sid}/{uid}/{lid}"));
        };
        let before = lesson.clone();
        switch_template(lesson, new_template);
        if *lesson != before {
            changed += 1;
        }
    }

    if changed > 0 {
        store.push_undo();
        store.bundle = candidate;
    }
    Ok(changed)
}

/// Deterministic zero-LLM conversion of an interaction item to `ListenAndPick` (`item.to_listening`),
/// using `turna_course_core::switch_runtime_type` with single-step Undo and returning the reversible `ItemPatch`.
pub fn convert_item_to_listening(
    store: &mut CourseStore,
    section_id: &str,
    unit_id: &str,
    lesson_id: &str,
    item_index: usize,
) -> Result<CoursePatch, String> {
    let lesson = store
        .bundle
        .sections
        .iter()
        .find(|s| s.id == section_id)
        .and_then(|s| s.units.iter().find(|u| u.id == unit_id))
        .and_then(|u| u.lessons.iter().find(|l| l.id == lesson_id))
        .ok_or_else(|| format!("未找到课时 {lesson_id}"))?;

    let items = iter_lesson_interactions(lesson);
    let before = items
        .get(item_index)
        .copied()
        .cloned()
        .ok_or_else(|| format!("课时 {lesson_id} 中未找到第 {} 题", item_index + 1))?;

    let item_id = before
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let mut after = switch_runtime_type(&before, InteractionType::ListenAndPick);
    normalize_item(&mut after);
    if let (Some(obj), Some(ref iid)) = (after.as_object_mut(), &item_id) {
        obj.insert("id".to_string(), Value::String(iid.clone()));
    }

    let patch = CoursePatch::ItemPatch {
        section_id: section_id.to_string(),
        unit_id: unit_id.to_string(),
        lesson_id: lesson_id.to_string(),
        item_index,
        item_id,
        before,
        after,
    };

    let mut candidate = store.bundle.clone();
    patch.apply(&mut candidate)?;
    store.push_undo();
    store.bundle = candidate;
    Ok(patch)
}

/// Async AI skill: generate a parallel similar practice item (`item.similar`) with a fresh ID.
pub async fn ai_generate_similar_item(
    client: &AiClient,
    cfg: &AiConfig,
    item: &Value,
    level: &str,
) -> Result<Value, String> {
    let rt = item
        .get("runtimeType")
        .and_then(Value::as_str)
        .unwrap_or("multipleChoice");
    let sys = "你是 Turna 教研出题专家。请仿照原题型与难度生成一道平行巩固新题，保留相同 runtimeType 与合法 Schema，仅输出单个 JSON 对象。";
    let user = format!(
        "目标 CEFR 等级：{level}；题型：{rt}。\n请基于下题生成一道考查相同知识点但语境/句子不同的平行新题：\n{}",
        serde_json::to_string_pretty(item).unwrap_or_default()
    );
    let mut new_item = client
        .chat_json(
            cfg,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            None,
        )
        .await
        .map_err(|e| e.to_string())?;
    // Guarantee fresh unique ID so inserting alongside original never collides
    let prefix: String = rt.chars().take(2).collect();
    if let Some(obj) = new_item.as_object_mut() {
        obj.insert(
            "id".to_string(),
            Value::String(CourseBundle::next_short_id(if prefix.is_empty() {
                "it"
            } else {
                &prefix
            })),
        );
        if !obj.contains_key("runtimeType") {
            obj.insert("runtimeType".to_string(), Value::String(rt.to_string()));
        }
    }
    normalize_item(&mut new_item);
    Ok(new_item)
}

/// Async AI skill: strengthen MCQ distractors (`item.distractor_boost`) to be plausible,
/// length-balanced, unique, and unambiguous at CEFR `level`, preserving item `id` & `runtimeType`.
pub async fn ai_boost_distractors(
    client: &AiClient,
    cfg: &AiConfig,
    item: &Value,
    level: &str,
) -> Result<Value, String> {
    let orig_id = item
        .get("id")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let orig_rt = item
        .get("runtimeType")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let sys = "你是 Turna 选择题干扰项强化专家。请改写给定选择题的错误干扰项（options），使其满足：\
               1. 至少 4 个互不重复选项；2. 长度与语法形态均衡、具迷惑性但绝无歧义；\
               3. 严格保持正确答案与 correctIndex 一致，不改 id 和 runtimeType；仅输出单个合法 JSON 对象。";
    let user = format!(
        "目标 CEFR 等级：{level}。\n原题 JSON：\n{}",
        serde_json::to_string_pretty(item).unwrap_or_default()
    );
    let mut updated = client
        .chat_json(
            cfg,
            &[ChatMessage::system(sys), ChatMessage::user(user)],
            None,
            None,
        )
        .await
        .map_err(|e| e.to_string())?;
    if let Some(obj) = updated.as_object_mut() {
        if let Some(id) = orig_id {
            obj.insert("id".to_string(), Value::String(id));
        }
        if let Some(rt) = orig_rt {
            obj.insert("runtimeType".to_string(), Value::String(rt));
        }
    }
    normalize_item(&mut updated);
    Ok(updated)
}
