//! Experience OS Peripheral & Deterministic Skills.
//!
//! Includes:
//! - `ocr_skill`: local offline Tesseract CLI OCR (never logs extracted text)
//! - `screenshot_skill`: in-memory RGBA -> PNG base64 -> multimodal AI UI review
//! - `voice_skill`: offline speech-to-text with closed-set `VoiceStatus` & 500-char clamp (never auto-submits)
//! - `pos_skill`: deterministic POS suggestion aligned with canonical `POS_CHOICES`
//! - `term_conflict_skill`: arbitration proposals for `detect_term_conflicts`
//! - `outline_skill`: zero-LLM indented/markdown bullet list -> Units & Lessons shell generator
//! - `git_skill`: Git status / ahead-behind / conventional commit message suggestion
//! - `save_brief` / `publish_brief`: post-save & pre-publish operational briefs

use std::io::Cursor;
use std::path::Path;
use std::process::Command;

use base64::Engine as _;
use image::{ImageBuffer, ImageFormat, Rgba};
use turna_ai::{AiClient, AiConfig, ContentPart};
use turna_course_core::{
    audit_course, detect_term_conflicts, CourseBundle, CourseStore, Lesson, ProblemLevel, Unit,
};

// ── 1. Local Offline OCR Skill (Tesseract CLI) ─────────────────────────────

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
    let lang_arg = if lang.trim().is_empty() {
        "chi_sim+eng+tur"
    } else {
        lang.trim()
    };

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
                    error: Some(format!("未检测到本机 tesseract CLI（请先安装 Tesseract OCR 并加入 PATH）: {e}")),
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

/// Offline one-shot speech capture.
/// Never auto-submits Enter; always returns closed-set `VoiceStatus` + clamped transcript.
pub fn run_voice_skill(whisper_cli_path: Option<&str>, _lang: &str) -> VoiceCaptureResult {
    // Optional user-configured local whisper-cli binary check
    if let Some(bin) = whisper_cli_path.map(str::trim).filter(|s| !s.is_empty()) {
        if !Path::new(bin).exists() {
            return VoiceCaptureResult {
                status: VoiceStatus::Unavailable,
                transcript: String::new(),
                message: format!("未找到配置的 whisper-cli 路径: {bin}"),
            };
        }
    }

    #[cfg(target_os = "windows")]
    {
        let script = r#"
Add-Type -AssemblyName System.Speech -ErrorAction Stop
$rec = New-Object System.Speech.Recognition.SpeechRecognitionEngine
$rec.LoadGrammar((New-Object System.Speech.Recognition.DictationGrammar))
$rec.SetInputToDefaultAudioDevice()
$res = $rec.Recognize([TimeSpan]::FromSeconds(5))
if ($null -ne $res -and $res.Text) {
    [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
    Write-Output $res.Text
}
"#;
        match Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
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
        VoiceCaptureResult {
            status: VoiceStatus::Unavailable,
            transcript: String::new(),
            message: "当前平台未配置本地离线语音引擎（可在设置中指定 whisper-cli 路径）".to_string(),
        }
    }
}

// ── 4. Deterministic POS Skill ─────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct PosSuggestion {
    pub word_id: String,
    pub term: String,
    pub current_pos: String,
    pub suggested_pos: String,
    pub reason: String,
}

/// Suggest canonical POS tags strictly from `turna_course_core::POS_TAGS` (matching
/// `pos_constants.py`, `tool/course_cli.py`, and Flutter `PosTag` enum) for vocab entries
/// that have missing or non-canonical POS labels.
pub fn run_pos_skill(bundle: &CourseBundle) -> Vec<PosSuggestion> {
    let mut out = Vec::new();
    for v in &bundle.vocab {
        let cur_raw = v
            .extra
            .get("pos")
            .and_then(|val| val.as_str())
            .unwrap_or("");
        let cur = cur_raw.trim().to_ascii_lowercase();
        let needs = cur.is_empty() || !turna_course_core::POS_TAGS.contains(&cur.as_str());
        if !needs {
            continue;
        }
        let t = v.term.trim();
        let lower = t.to_lowercase();
        let (suggested, reason) = if cur == "particle" {
            ("determiner", "particle 已在规范词性表中替换为 determiner")
        } else if lower.ends_with("mak") || lower.ends_with("mek") {
            ("verb", "以 -mak/-mek 结尾的土耳其语动词不定式")
        } else if matches!(
            lower.as_str(),
            "ben" | "sen" | "o" | "biz" | "siz" | "onlar"
        ) {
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
            "sıfır" | "bir" | "iki" | "üç" | "dört" | "beş" | "altı" | "yedi" | "sekiz" | "dokuz" | "on"
        ) {
            ("numeral", "常见基数词")
        } else if matches!(lower.as_str(), "ve" | "ama" | "fakat" | "veya" | "çünkü") {
            ("conjunction", "常见连词")
        } else if v.translation.contains("的") && !v.translation.contains("东西") {
            ("adjective", "中文释义带「的」，疑似形容词")
        } else {
            ("noun", "默认回退名词，请作者抽检确认")
        };
        out.push(PosSuggestion {
            word_id: v.id.clone(),
            term: v.term.clone(),
            current_pos: cur_raw.to_string(),
            suggested_pos: suggested.to_string(),
            reason: reason.to_string(),
        });
    }
    out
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
                (format!("vocab:{}", c.vocab_id), c.term.clone(), c.vocab_translation.clone()),
                (format!("expr:{}", c.expr_id), c.term.clone(), c.expr_translation.clone()),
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
}

/// Parse indented or markdown multi-level outline text into Units and Lessons (zero LLM).
///
/// Examples supported:
/// ```text
/// - 第一单元：问候与自我介绍
///   - 你好与再见
///   - 询问姓名
/// ## 第二单元：数字与时间
/// - 数字 1-10
/// ```
pub fn parse_outline_text(text: &str) -> Vec<OutlineDraftUnit> {
    let mut units: Vec<OutlineDraftUnit> = Vec::new();
    let mut in_heading_unit = false;
    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let indent = raw_line
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .map(|c| if c == '\t' { 2 } else { 1 })
            .sum::<usize>();

        let is_explicit_heading = trimmed.starts_with("## ") || trimmed.starts_with("# ");
        let is_bullet = trimmed.starts_with("- ")
            || trimmed.starts_with("* ")
            || trimmed.starts_with("• ")
            || trimmed.starts_with("· ");
        let is_lesson_line =
            indent >= 2 || trimmed.starts_with("### ") || (in_heading_unit && is_bullet);
        let is_heading_unit =
            is_explicit_heading || (indent == 0 && !is_lesson_line && !trimmed.starts_with("### "));

        let clean_title = trimmed
            .trim_start_matches('#')
            .trim_start()
            .trim_start_matches(['-', '*', '•', '·'])
            .trim()
            .to_string();
        if clean_title.is_empty() {
            continue;
        }

        if is_lesson_line {
            if units.is_empty() {
                units.push(OutlineDraftUnit {
                    name: "新单元 1".to_string(),
                    lessons: Vec::new(),
                });
            }
            units.last_mut().unwrap().lessons.push(clean_title);
        } else if is_heading_unit {
            in_heading_unit = is_explicit_heading;
            units.push(OutlineDraftUnit {
                name: clean_title,
                lessons: Vec::new(),
            });
        }
    }
    units
}

/// Deterministically create Unit/Lesson shells in `section_id` from outline text (Undo-able).
pub fn apply_outline_to_section(
    store: &mut CourseStore,
    section_id: &str,
    outline_text: &str,
) -> Result<(usize, usize), String> {
    let parsed = parse_outline_text(outline_text);
    if parsed.is_empty() {
        return Err("未能从大纲文本中解析出单元或课时，请使用缩进列表或 Markdown 标题".to_string());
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
        let mut lessons = Vec::new();
        for lname in du.lessons {
            let lid = CourseBundle::next_short_id("l");
            lessons.push(Lesson {
                id: lid,
                name: lname,
                template: Some("standard".to_string()),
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

// ── 7. Git Summary & Commit Message Skill ──────────────────────────────────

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
    let has_resources = changed_paths.iter().any(|p| {
        p.contains("vocab") || p.contains("expressions") || p.contains("grammar")
    });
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

// ── 8. SaveBrief & PublishBrief ────────────────────────────────────────────

pub fn build_save_brief(store: &CourseStore, auto_changes: usize) -> String {
    let err_cnt = store
        .last_problems
        .iter()
        .filter(|p| p.level == ProblemLevel::Error)
        .count();
    let warn_cnt = store
        .last_problems
        .iter()
        .filter(|p| p.level == ProblemLevel::Warning)
        .count();
    let empty_lessons = audit_course(&store.bundle, 100)
        .into_iter()
        .filter(|f| f.kind == "empty_lesson")
        .count();
    let mut parts = vec![format!(
        "💾 SaveBrief：{} 章 / {} 词 / {} 语法",
        store.bundle.sections.len(),
        store.bundle.vocab.len(),
        store.bundle.grammar_points.len()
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
    parts.join(" · ")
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
