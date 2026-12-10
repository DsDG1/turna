//! AI Course Workshop: Project Library <-> 4-Stage Canvas (Materials / Knowledge / Draft / Import).
//!
//! Full parity with `tool/gui/src/dialogs/workshop_window.py` & `widgets/workshop_canvas.py`:
//! - `tool/var/textbooks/` default storage + `last_project_id` auto-resume
//! - MD/TXT/DOCX/PDF source loading + batch concurrent chapter extraction with ETA
//! - Custom `extraction_prompts` overrides wired (7-block Turkish<->Chinese pack)
//! - Extraction quality audit + targeted re-extraction (vocab / expression / grammar)
//! - Stage 3 AttachmentBar (images -> `chat_multimodal`, PDF/DOCX/TXT docs -> context),
//!   PromptTemplateBar (`[genre]` + 20 history), ChatExpand modal, Bubble Pool popover,
//!   and real-time 7-step pipeline progress
//! - Stage 4 grounded coverage, 6-dim quality drilldown, local Unit/Lesson regeneration,
//!   web preview, Diff, AI fix, quality fix, restore previous draft, and flexible import target
//!   (new section / merge / force replace / append lessons into chosen Unit + resource merge).

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;

use base64::Engine as _;
use egui::{Color32, ComboBox, Context, Key, Modifiers, RichText, ScrollArea, TextEdit, Ui};
use serde_json::{json, Value};
use tokio::runtime::Runtime;
use turna_ai::{
    ai_edit_section, ai_fill_needs_review, ai_fix_section_problems, analyze_extraction_quality,
    classify_document_with_ai, compute_draft_coverage, convert_chapters_to_sections,
    count_pool_kinds, evaluate_unit_spiral, extract_chapter_knowledge_with_preset,
    extract_chapters_concurrent_with_progress, format_hygiene_line, load_last_project_id,
    load_source_text, probe_section_hygiene, profile_document, reextract_chapter_by_quality,
    reextract_knowledge_targeted, regenerate_lesson_in_section, regenerate_unit_in_section,
    run_generation_pipeline_resumable, save_last_project_id, score_section_quality,
    split_chapters_auto, validate_section_with_native, AiClient, AiConfig, ChatMessage,
    ContentPart, DocumentKind, DocumentProfile, DraftGenerationRequest, ExtractionContext,
    GenerationMode, GenerationSummary, KnowledgeItem, KnowledgePromptTemplates, ModelRole,
    PipelineResumeState, PipelineStep, PromptLibrary, QualityReport, StepStatus, TextbookPreset,
    TextbookProject, WorkshopStage,
};
use turna_course_core::{
    apply_bulk_import, apply_lessons_into_unit, apply_section_merge, apply_units_into_section,
    build_section_merge_plan, diff_sections, merge_section_resources_into_bundle,
    parse_section_draft, plan_bulk_import, preview_section_merge, validate_section_for_merge,
    CourseStore, ImportStrategy, MergeItemAction, Problem, ProblemLevel, Section,
};

const MAX_ATTACHMENTS: usize = 50;
const MAX_ATTACHMENT_TEXT_CHARS: usize = 12_000;
const ATTACHMENT_IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp"];
const ATTACHMENT_DOC_EXTS: &[&str] = &["pdf", "doc", "docx", "md", "txt", "csv", "json"];

use crate::dialogs::diff_view::{show_diff_view_dialog, DiffDialogOutcome, DiffViewState};
use crate::settings::AppSettings;
use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::views::SelectedNode;

#[derive(Debug, Clone)]
pub enum WorkshopAction {
    None,
    JumpToEditor(SelectedNode),
    JumpToTeacher(SelectedNode),
    OpenWebPreview(String),
    TriggerOcrFile(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImportTargetMode {
    #[default]
    Section,
    IntoExistingSection,
    IntoExistingUnit,
}

#[derive(Debug, Clone)]
pub struct WorkshopAttachment {
    pub name: String,
    pub is_image: bool,
    pub data_url_or_text: String,
    pub source_path: Option<PathBuf>,
}

pub enum WorkshopEvent {
    DocumentClassified(DocumentProfile),
    ChapterExtracted {
        chapter_idx: usize,
        items: Vec<KnowledgeItem>,
        cascaded: bool,
    },
    TargetedExtracted {
        chapter_idx: usize,
        kind: String,
        items: Vec<KnowledgeItem>,
    },
    QualityReextracted {
        chapter_idx: usize,
        items: Vec<KnowledgeItem>,
    },
    BatchChapterDone {
        chapter_idx: usize,
        done: usize,
        total: usize,
        eta_secs: u64,
        items: Vec<KnowledgeItem>,
    },
    BatchChapterError {
        chapter_idx: usize,
        done: usize,
        total: usize,
        error: String,
    },
    BatchAllDone {
        total: usize,
        total_items: usize,
        error_count: usize,
    },
    PipelineProgress(Vec<PipelineStep>),
    PipelineFinished {
        steps: Vec<PipelineStep>,
        section_json: Value,
        quality: Option<QualityReport>,
        summary: GenerationSummary,
        explanation: String,
    },
    PipelineCancelled {
        resume: PipelineResumeState,
    },
    DraftUpdateProposed {
        before: Section,
        after: Section,
        notice: String,
    },
    #[allow(dead_code)]
    DraftUpdated {
        section_json: Value,
        notice: String,
    },
    ChatDelta(String),
    ChatDone,
    Error(String),
}

pub struct WorkshopState {
    pub projects_root: PathBuf,
    pub projects: Vec<TextbookProject>,
    pub active_project: Option<TextbookProject>,
    pub new_project_name: String,
    pub new_project_lang: String,

    // Stage 1: Materials
    pub textbook_preset: TextbookPreset,
    pub extract_concurrency: usize,
    pub chapter_keep: BTreeSet<usize>,
    pub preview_chapter_idx: Option<usize>,

    // Stage 2: Knowledge review
    pub selected_chapter_idx: usize,
    pub knowledge_search: String,
    pub knowledge_kind_filter: String,
    pub knowledge_chapter_filter: Option<usize>,
    pub focus_item_ids: BTreeSet<String>,

    // Stage 3: Draft params
    pub topic: String,
    pub level: String,
    pub unit_count: usize,
    pub lessons_per_unit: usize,
    pub template: String,
    pub mode: GenerationMode,
    pub mode_initialized: bool,
    pub design_brief: String,
    pub extra_prompt: String,
    pub skip_fix: bool,
    pub skip_explain: bool,
    pub resume_state: Option<PipelineResumeState>,
    #[allow(dead_code)]
    pub raw_json_open: bool,
    pub raw_json_buf: String,

    // Prompt library & Stage 3 widgets
    pub prompt_lib_path: PathBuf,
    pub prompt_library: PromptLibrary,
    pub new_tpl_name: String,
    pub attachments: Vec<WorkshopAttachment>,
    pub preview_attachment_idx: Option<usize>,
    pub chat_expanded: bool,
    pub bubble_popover_open: bool,

    // Chat input
    pub chat_input: String,
    pub streaming_reply: String,

    // Pipeline & Stage 4 Import state
    pub pipeline_steps: Vec<PipelineStep>,
    pub last_quality: Option<QualityReport>,
    pub last_summary: Option<GenerationSummary>,
    pub last_explanation: String,
    pub import_target_mode: ImportTargetMode,
    pub import_strategy: ImportStrategy,
    pub target_section_id: String,
    pub target_unit_id: String,
    pub show_bulk_preview: bool,
    pub draft_diff_modal: Option<String>,
    pub stage4_diff_state: DiffViewState,
    pending_stage4_update: Option<(Section, String)>,
    pub last_imported_node: Option<SelectedNode>,
    pub regen_instruction: String,

    pub busy: bool,
    pub busy_label: String,
    pub status_notice: Option<(String, bool)>,
    pub batch_errors: Vec<(usize, String)>,
    pub cancel_flag: Arc<AtomicBool>,
    rx: mpsc::Receiver<WorkshopEvent>,
    tx: mpsc::Sender<WorkshopEvent>,
}

impl WorkshopState {
    pub fn new(projects_root: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        let projects = TextbookProject::load_all(&projects_root);
        let active_project = load_last_project_id(&projects_root)
            .and_then(|last_id| projects.iter().find(|p| p.id == last_id).cloned());
        let prompt_lib_path = projects_root
            .parent()
            .unwrap_or(&projects_root)
            .join("prompt_library.json");
        let prompt_library = PromptLibrary::load(&prompt_lib_path);
        Self {
            projects_root,
            projects,
            active_project,
            new_project_name: "新 AI 课程项目".to_string(),
            new_project_lang: "tr".to_string(),
            textbook_preset: TextbookPreset::General,
            extract_concurrency: 2,
            chapter_keep: BTreeSet::new(),
            preview_chapter_idx: None,
            selected_chapter_idx: 1,
            knowledge_search: String::new(),
            knowledge_kind_filter: "all".to_string(),
            knowledge_chapter_filter: None,
            focus_item_ids: BTreeSet::new(),
            topic: "咖啡馆点单与问候".to_string(),
            level: "A1".to_string(),
            unit_count: 1,
            lessons_per_unit: 3,
            template: "intro".to_string(),
            mode: GenerationMode::Refine,
            mode_initialized: false,
            design_brief: String::new(),
            extra_prompt: String::new(),
            skip_fix: false,
            skip_explain: false,
            resume_state: None,
            raw_json_open: false,
            raw_json_buf: String::new(),
            prompt_lib_path,
            prompt_library,
            new_tpl_name: String::new(),
            attachments: Vec::new(),
            preview_attachment_idx: None,
            chat_expanded: false,
            bubble_popover_open: false,
            chat_input: String::new(),
            streaming_reply: String::new(),
            pipeline_steps: Vec::new(),
            last_quality: None,
            last_summary: None,
            last_explanation: String::new(),
            import_target_mode: ImportTargetMode::Section,
            import_strategy: ImportStrategy::AppendAsNew,
            target_section_id: String::new(),
            target_unit_id: String::new(),
            show_bulk_preview: false,
            draft_diff_modal: None,
            stage4_diff_state: DiffViewState::default(),
            pending_stage4_update: None,
            last_imported_node: None,
            regen_instruction: "请重写本节/本课，提高题型多样性与例句地道性".to_string(),
            busy: false,
            busy_label: String::new(),
            status_notice: None,
            batch_errors: Vec::new(),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            rx,
            tx,
        }
    }

    #[allow(dead_code)]
    pub fn image_attachment_count(&self) -> usize {
        self.attachments.iter().filter(|a| a.is_image).count()
    }

    pub fn sync_chapter_keep(&mut self) {
        if let Some(proj) = &self.active_project {
            if self.chapter_keep.is_empty() && !proj.chapters.is_empty() {
                for ch in &proj.chapters {
                    self.chapter_keep.insert(ch.idx);
                }
            }
            if !proj.chapters.is_empty()
                && !proj.chapters.iter().any(|c| c.idx == self.selected_chapter_idx)
            {
                self.selected_chapter_idx = proj.chapters[0].idx;
            }
        }
    }

    pub fn has_unfinished_draft(&self) -> bool {
        self.active_project
            .as_ref()
            .is_some_and(|p| p.draft_section_json.is_some() && p.stage != WorkshopStage::Materials)
            || self.projects.iter().any(|p| p.draft_section_json.is_some())
    }

    pub fn poll_events(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                WorkshopEvent::DocumentClassified(prof) => {
                    self.busy = false;
                    self.textbook_preset = TextbookPreset::from_document_kind(prof.kind);
                    if let Some(proj) = &mut self.active_project {
                        proj.profile = Some(prof.clone());
                        let _ = proj.save_to_dir(&self.projects_root);
                    }
                    self.status_notice = Some((
                        format!("AI 分类结果：{}（{:.0}%）— {}", prof.kind.label(), prof.confidence * 100.0, prof.reason),
                        false,
                    ));
                }
                WorkshopEvent::ChapterExtracted {
                    chapter_idx,
                    items,
                    cascaded,
                } => {
                    self.busy = false;
                    let count = items.len();
                    if let Some(proj) = &mut self.active_project {
                        proj.knowledge.retain(|k| k.chapter_idx != chapter_idx);
                        proj.knowledge.extend(items);
                        proj.stage = WorkshopStage::Knowledge;
                        let _ = proj.save_to_dir(&self.projects_root);
                    }
                    let extra = if cascaded {
                        "（部分窗口自动降级为仅词汇抽取）"
                    } else {
                        ""
                    };
                    self.status_notice = Some((
                        format!("第 {chapter_idx} 章抽取完成：共 {count} 条知识点{extra}"),
                        false,
                    ));
                }
                WorkshopEvent::QualityReextracted { chapter_idx, items } => {
                    self.busy = false;
                    let count = items.len();
                    if let Some(proj) = &mut self.active_project {
                        proj.knowledge.retain(|k| k.chapter_idx != chapter_idx);
                        proj.knowledge.extend(items);
                        let _ = proj.save_to_dir(&self.projects_root);
                    }
                    self.status_notice = Some((
                        format!("第 {chapter_idx} 章质量回灌重抽完成：共 {count} 条修正知识点"),
                        false,
                    ));
                }
                WorkshopEvent::TargetedExtracted {
                    chapter_idx,
                    kind,
                    items,
                } => {
                    self.busy = false;
                    let mut added = 0usize;
                    if let Some(proj) = &mut self.active_project {
                        for it in items {
                            let exists = proj.knowledge.iter().any(|k| {
                                k.kind == it.kind && k.term.eq_ignore_ascii_case(&it.term)
                            });
                            if !exists {
                                proj.knowledge.push(it);
                                added += 1;
                            }
                        }
                        let _ = proj.save_to_dir(&self.projects_root);
                    }
                    self.status_notice = Some((
                        format!("第 {chapter_idx} 章定向补抽 [{kind}] 完成：新增 {added} 条"),
                        false,
                    ));
                }
                WorkshopEvent::BatchChapterDone {
                    chapter_idx,
                    done,
                    total,
                    eta_secs,
                    items,
                } => {
                    if let Some(proj) = &mut self.active_project {
                        proj.knowledge.retain(|k| k.chapter_idx != chapter_idx);
                        proj.knowledge.extend(items);
                        let _ = proj.save_to_dir(&self.projects_root);
                    }
                    self.busy_label = format!(
                        "批量抽取中 [{done}/{total}] · 预计剩余 ~{eta_secs}s"
                    );
                }
                WorkshopEvent::BatchChapterError {
                    chapter_idx,
                    done,
                    total,
                    error,
                } => {
                    self.batch_errors.push((chapter_idx, error.clone()));
                    self.busy_label = format!(
                        "批量抽取中 [{done}/{total}] · {} 失败",
                        self.batch_errors.len()
                    );
                }
                WorkshopEvent::BatchAllDone {
                    total,
                    total_items,
                    error_count,
                } => {
                    self.busy = false;
                    if let Some(proj) = &mut self.active_project {
                        proj.stage = WorkshopStage::Knowledge;
                        let _ = proj.save_to_dir(&self.projects_root);
                    }
                    if error_count > 0 {
                        self.status_notice = Some((
                            format!(
                                "批量抽取完成：{total} 章共 {total_items} 条（{error_count} 章失败，如第 {} 章）",
                                self.batch_errors.first().map(|(c, _)| *c).unwrap_or(0)
                            ),
                            true,
                        ));
                    } else {
                        self.status_notice = Some((
                            format!("全部 {total} 章批量抽取完成：共 {total_items} 条知识点"),
                            false,
                        ));
                    }
                }
                WorkshopEvent::PipelineProgress(steps) => {
                    self.pipeline_steps = steps;
                }
                WorkshopEvent::PipelineFinished {
                    steps,
                    section_json,
                    quality,
                    summary,
                    explanation,
                } => {
                    self.busy = false;
                    self.resume_state = None;
                    self.pipeline_steps = steps;
                    self.last_quality = quality;
                    self.last_summary = Some(summary);
                    self.last_explanation = explanation;
                    if let Some(proj) = &mut self.active_project {
                        proj.set_draft_preserving_previous(section_json);
                        proj.stage = WorkshopStage::Import;
                        let _ = proj.save_to_dir(&self.projects_root);
                    }
                    self.status_notice = Some((
                        "7 步流水线草稿生成完成，已切换至「④ 导入与审阅」".to_string(),
                        false,
                    ));
                }
                WorkshopEvent::PipelineCancelled { resume } => {
                    self.busy = false;
                    self.pipeline_steps = resume.steps.clone();
                    let completed = resume.completed_lesson_ids.len();
                    let has_outline = resume.outline.is_some();
                    self.resume_state = Some(resume);
                    self.status_notice = Some((
                        format!(
                            "⏹ 流水线已暂停（保留断点：{}，已完成 {completed} 课），可点击「▶ 从断点继续」",
                            if has_outline { "含大纲" } else { "未完成大纲" }
                        ),
                        false,
                    ));
                }
                WorkshopEvent::DraftUpdateProposed {
                    before,
                    after,
                    notice,
                } => {
                    self.busy = false;
                    let rep = diff_sections(&before, &after);
                    self.stage4_diff_state.open_report(
                        "Stage 4 草稿修订三色 Diff 确认",
                        format!("{notice} — 章节：{} ({})", after.name, after.id),
                        rep,
                        true,
                    );
                    self.pending_stage4_update = Some((after, notice));
                }
                WorkshopEvent::DraftUpdated {
                    section_json,
                    notice,
                } => {
                    self.busy = false;
                    if let Ok(sec) = parse_section_draft(&section_json) {
                        self.last_quality = Some(score_section_quality(&sec));
                    }
                    if let Some(proj) = &mut self.active_project {
                        proj.set_draft_preserving_previous(section_json);
                        let _ = proj.save_to_dir(&self.projects_root);
                    }
                    self.status_notice = Some((notice, false));
                }
                WorkshopEvent::ChatDelta(delta) => {
                    self.streaming_reply.push_str(&delta);
                }
                WorkshopEvent::ChatDone => {
                    self.busy = false;
                    let reply = std::mem::take(&mut self.streaming_reply);
                    if !reply.is_empty() {
                        if let Some(proj) = &mut self.active_project {
                            proj.chat_history.push(ChatMessage::assistant(reply));
                            let _ = proj.save_to_dir(&self.projects_root);
                        }
                    }
                }
                WorkshopEvent::Error(err) => {
                    self.busy = false;
                    self.status_notice = Some((err, true));
                }
            }
        }
    }
}

/// Render the AI Course Workshop.
#[allow(clippy::too_many_arguments)]
pub fn show_workshop_view(
    ctx: &Context,
    ui: &mut Ui,
    store: &mut CourseStore,
    state: &mut WorkshopState,
    settings: &AppSettings,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
) -> WorkshopAction {
    if !state.mode_initialized {
        state.mode = if settings
            .ai_pipeline_default_mode
            .eq_ignore_ascii_case("fast")
        {
            GenerationMode::Fast
        } else {
            GenerationMode::Refine
        };
        state.mode_initialized = true;
    }
    state.poll_events();
    state.sync_chapter_keep();
    if state.busy {
        ctx.request_repaint();
    }

    // Handle drag-and-drop files onto the Workshop window
    let dropped: Vec<PathBuf> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .filter_map(|f| f.path.clone())
            .collect()
    });
    for path in dropped {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ATTACHMENT_IMAGE_EXTS.contains(&ext.as_str()) {
            if state.attachments.len() >= MAX_ATTACHMENTS {
                state.status_notice = Some((
                    format!("附件已达上限 {MAX_ATTACHMENTS} 个"),
                    true,
                ));
                continue;
            }
            if let Ok(bytes) = std::fs::read(&path) {
                let mime = match ext.as_str() {
                    "jpg" | "jpeg" => "image/jpeg",
                    "webp" => "image/webp",
                    "gif" => "image/gif",
                    "bmp" => "image/bmp",
                    _ => "image/png",
                };
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("image")
                    .to_string();
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                state.attachments.push(WorkshopAttachment {
                    name: name.clone(),
                    is_image: true,
                    data_url_or_text: format!("data:{mime};base64,{b64}"),
                    source_path: Some(path),
                });
                state.status_notice = Some((format!("已拖入图片附件：{name}"), false));
            }
        } else if ATTACHMENT_DOC_EXTS.contains(&ext.as_str()) {
            if let Some(proj) = &mut state.active_project {
                if let Ok(text) = load_source_text(&path) {
                    let prof = profile_document(&text);
                    state.textbook_preset = TextbookPreset::from_document_kind(prof.kind);
                    proj.profile = Some(prof);
                    proj.chapters = split_chapters_auto(&text);
                    proj.source_file = Some(path.display().to_string());
                    proj.is_blank = false;
                    state.chapter_keep = proj.chapters.iter().map(|c| c.idx).collect();
                    let _ = proj.save_to_dir(&state.projects_root);
                    state.status_notice = Some((
                        format!("已拖入教材：共切分 {} 章", proj.chapters.len()),
                        false,
                    ));
                }
            }
        }
    }

    if state.active_project.is_none() {
        show_project_library(ui, state);
        return WorkshopAction::None;
    }

    let mut action = WorkshopAction::None;

    // Header: Back to library + 4-stage indicator buttons
    ui.horizontal(|ui| {
        if ui.button("← 项目库").clicked() {
            if let Some(proj) = state.active_project.take() {
                let _ = proj.save_to_dir(&state.projects_root);
                state.projects = TextbookProject::load_all(&state.projects_root);
            }
            state.chapter_keep.clear();
            state.focus_item_ids.clear();
            return;
        }
        if let Some(proj) = &mut state.active_project {
            ui.heading(format!("✨ {}", proj.name));
            ui.separator();
            let stages = [
                (WorkshopStage::Materials, "① 素材"),
                (WorkshopStage::Knowledge, "② 知识"),
                (WorkshopStage::Draft, "③ 草稿"),
                (WorkshopStage::Import, "④ 导入审阅"),
            ];
            for (st, label) in stages {
                let active = proj.stage == st;
                let text = if active {
                    RichText::new(label).strong().color(BRAND_TEAL)
                } else {
                    RichText::new(label)
                };
                if ui.selectable_label(active, text).clicked() {
                    proj.stage = st;
                    let _ = proj.save_to_dir(&state.projects_root);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if state.busy {
                    if ui.small_button("⏹ 取消任务").clicked() {
                        state.cancel_flag.store(true, Ordering::Relaxed);
                    }
                    ui.spinner();
                    ui.label(&state.busy_label);
                }
            });
        }
    });

    if let Some((msg, is_err)) = &state.status_notice {
        ui.colored_label(if *is_err { DANGER_RED } else { SUCCESS_GREEN }, msg);
    }
    ui.separator();

    let Some(stage) = state.active_project.as_ref().map(|p| p.stage) else {
        return WorkshopAction::None;
    };

    match stage {
        WorkshopStage::Materials => {
            show_materials_stage(ctx, ui, state, settings, ai_client, ai_cfg, rt);
        }
        WorkshopStage::Knowledge => {
            show_knowledge_stage(ctx, ui, store, state, settings, ai_client, ai_cfg, rt);
        }
        WorkshopStage::Draft => {
            action = show_draft_stage(ctx, ui, store, state, ai_client, ai_cfg, rt);
        }
        WorkshopStage::Import => {
            action = show_import_stage(ctx, ui, store, state, ai_client, ai_cfg, rt);
        }
    }

    // Footer bar: model / cache / token usage (USD + CNY)
    ui.separator();
    ui.horizontal(|ui| {
        let sum = ai_client.usage.summary();
        let cache = ai_client.cache.stats();
        ui.weak(format!(
            "JSON: {} · Chat: {} · 缓存命中 {}/{} · 今日 Tokens: {} (~¥{:.3} / ${:.4})",
            ai_cfg.model_for(ModelRole::Json),
            ai_cfg.model_for(ModelRole::Chat),
            cache.hits,
            cache.hits + cache.misses,
            sum.today.total_tokens,
            sum.today.estimated_cost_cny,
            sum.today.estimated_cost_usd
        ));
    });

    action
}

fn show_project_library(ui: &mut Ui, state: &mut WorkshopState) {
    ui.heading("✨ 课程工坊 · 项目库");
    ui.weak(format!(
        "存储目录：{} · 双轨道创作（教材切章抽取 / 空白 AI 对话创作）",
        state.projects_root.display()
    ));
    ui.separator();

    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("项目名:");
            ui.add(TextEdit::singleline(&mut state.new_project_name).desired_width(200.0));
            ui.label("目标语言:");
            ui.add(TextEdit::singleline(&mut state.new_project_lang).desired_width(60.0));
            if ui.button("✨ 新建空白 AI 项目").clicked() {
                let proj = TextbookProject::new_blank(
                    state.new_project_name.clone(),
                    state.new_project_lang.clone(),
                );
                let _ = proj.save_to_dir(&state.projects_root);
                save_last_project_id(&state.projects_root, &proj.id);
                state.active_project = Some(proj);
                state.projects = TextbookProject::load_all(&state.projects_root);
            }
            if ui.button("📖 从教材新建 (.md/.txt/.docx/.pdf)...").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("教材文档", &["md", "txt", "docx", "pdf"])
                    .pick_file()
                {
                    match load_source_text(&path) {
                        Ok(text) => {
                            let prof = profile_document(&text);
                            let chapters = split_chapters_auto(&text);
                            let mut proj = TextbookProject::new_blank(
                                path.file_stem()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("教材项目"),
                                state.new_project_lang.clone(),
                            );
                            proj.is_blank = false;
                            proj.stage = WorkshopStage::Materials;
                            proj.source_file = Some(path.display().to_string());
                            proj.profile = Some(prof);
                            proj.chapters = chapters;
                            let _ = proj.save_to_dir(&state.projects_root);
                            save_last_project_id(&state.projects_root, &proj.id);
                            state.active_project = Some(proj);
                            state.projects = TextbookProject::load_all(&state.projects_root);
                        }
                        Err(e) => {
                            state.status_notice = Some((format!("读取教材失败: {e}"), true));
                        }
                    }
                }
            }
        });
    });

    ui.add_space(10.0);
    ui.label(RichText::new(format!("已有项目 ({})", state.projects.len())).strong());
    ScrollArea::vertical().show(ui, |ui| {
        if state.projects.is_empty() {
            ui.weak("暂无工坊项目，点击上方按钮新建。");
        } else {
            let mut open_idx = None;
            let mut delete_id = None;
            for (i, p) in state.projects.iter().enumerate() {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let badge = if p.is_blank { "空白 AI" } else { "教材" };
                        ui.colored_label(BRAND_TEAL, format!("[{badge}]"));
                        ui.strong(&p.name);
                        ui.weak(format!(
                            "({}) · {} 章 · {} 知识点{}",
                            p.target_lang,
                            p.chapters.len(),
                            p.knowledge.len(),
                            if p.draft_section_json.is_some() {
                                " · 有草稿"
                            } else {
                                ""
                            }
                        ));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("🗑").on_hover_text("删除此工坊项目").clicked() {
                                delete_id = Some(p.id.clone());
                            }
                            if ui.button("打开 →").clicked() {
                                open_idx = Some(i);
                            }
                        });
                    });
                });
                ui.add_space(4.0);
            }
            if let Some(idx) = open_idx {
                let p = state.projects[idx].clone();
                save_last_project_id(&state.projects_root, &p.id);
                state.active_project = Some(p);
            } else if let Some(pid) = delete_id {
                let dir = state.projects_root.join(&pid);
                if dir.exists() {
                    let _ = std::fs::remove_dir_all(&dir);
                }
                state.projects = TextbookProject::load_all(&state.projects_root);
                state.status_notice = Some((format!("已删除项目 {pid}"), false));
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn show_materials_stage(
    ctx: &Context,
    ui: &mut Ui,
    state: &mut WorkshopState,
    settings: &AppSettings,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
) {
    let Some(proj) = &mut state.active_project else {
        return;
    };

    let mut trigger_batch_all = false;
    let mut trigger_ai_classify = false;
    ui.horizontal_wrapped(|ui| {
        if ui.button("📂 载入/替换教材 (.md / .txt / .docx / .pdf)").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("教材文档", &["md", "txt", "docx", "pdf"])
                .pick_file()
            {
                match load_source_text(&path) {
                    Ok(text) => {
                        let prof = profile_document(&text);
                        state.textbook_preset = TextbookPreset::from_document_kind(prof.kind);
                        proj.profile = Some(prof);
                        proj.chapters = split_chapters_auto(&text);
                        proj.source_file = Some(path.display().to_string());
                        state.chapter_keep = proj.chapters.iter().map(|c| c.idx).collect();
                        let _ = proj.save_to_dir(&state.projects_root);
                    }
                    Err(e) => {
                        state.status_notice = Some((format!("读取失败: {e}"), true));
                    }
                }
            }
        }
        ui.label("抽取预设:");
        let preset_spec = state.textbook_preset.spec();
        ComboBox::from_id_salt("ws_textbook_preset")
            .selected_text(preset_spec.label)
            .width(100.0)
            .show_ui(ui, |ui| {
                for &pr in TextbookPreset::ALL {
                    let sp = pr.spec();
                    ui.selectable_value(&mut state.textbook_preset, pr, sp.label)
                        .on_hover_text(sp.description);
                }
            });
        ui.label("并发:");
        ui.add(egui::DragValue::new(&mut state.extract_concurrency).range(1..=3));

        if !proj.chapters.is_empty() {
            if ui.small_button("全选").clicked() {
                state.chapter_keep = proj.chapters.iter().map(|c| c.idx).collect();
            }
            if ui.small_button("反选").clicked() {
                let all: BTreeSet<usize> = proj.chapters.iter().map(|c| c.idx).collect();
                state.chapter_keep = all.difference(&state.chapter_keep).copied().collect();
            }
            let keep_cnt = proj
                .chapters
                .iter()
                .filter(|c| state.chapter_keep.contains(&c.idx))
                .count();
            if ui
                .add_enabled(
                    !state.busy && keep_cnt > 0,
                    egui::Button::new(format!("⚡ 并发抽取已选 {keep_cnt} 章")),
                )
                .clicked()
            {
                trigger_batch_all = true;
            }
            if ui
                .add_enabled(!state.busy, egui::Button::new("🤖 AI 识别体裁"))
                .clicked()
            {
                trigger_ai_classify = true;
            }
        }
        if let Some(prof) = &proj.profile {
            ui.colored_label(
                BRAND_TEAL,
                format!(
                    "识别：{} ({:.0}%) — {}",
                    prof.kind.label(),
                    prof.confidence * 100.0,
                    prof.reason
                ),
            );
        }
    });
    ui.weak("支持直接拖入 .md/.txt/.docx/.pdf 教材文件或 .png/.jpg 图片附件。");
    ui.separator();

    let mut trigger_extract: Option<usize> = None;
    ScrollArea::vertical().show(ui, |ui| {
        if proj.chapters.is_empty() {
            ui.weak("尚未载入教材章节（空白项目可直接跳至「③ 草稿」阶段，或直接拖入文档）。");
        } else {
            for ch in &proj.chapters {
                let extracted_cnt = proj
                    .knowledge
                    .iter()
                    .filter(|k| k.chapter_idx == ch.idx)
                    .count();
                let mut keep = state.chapter_keep.contains(&ch.idx);
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut keep, "").changed() {
                            if keep {
                                state.chapter_keep.insert(ch.idx);
                            } else {
                                state.chapter_keep.remove(&ch.idx);
                            }
                        }
                        ui.colored_label(BRAND_TEAL, format!("Ch.{}", ch.idx));
                        ui.strong(&ch.title);
                        ui.weak(format!(
                            "({} 字符 · 已抽 {} 条)",
                            ch.markdown.chars().count(),
                            extracted_cnt
                        ));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled(!state.busy, egui::Button::new("🤖 AI 抽取本章"))
                                .clicked()
                            {
                                trigger_extract = Some(ch.idx);
                            }
                            if ui.small_button("👁 预览原文").clicked() {
                                state.preview_chapter_idx = Some(ch.idx);
                            }
                        });
                    });
                });
                ui.add_space(4.0);
            }
        }
    });

    if let Some(pidx) = state.preview_chapter_idx {
        if let Some(ch) = proj.chapters.iter().find(|c| c.idx == pidx) {
            let mut pop_open = true;
            egui::Window::new(format!("📖 章节原文预览：Ch.{} {}", ch.idx, ch.title))
                .open(&mut pop_open)
                .default_size([620.0, 420.0])
                .resizable(true)
                .show(ctx, |ui| {
                    ScrollArea::vertical().show(ui, |ui| {
                        ui.label(&ch.markdown);
                    });
                });
            if !pop_open {
                state.preview_chapter_idx = None;
            }
        }
    }

    let doc_kind = proj
        .profile
        .as_ref()
        .map(|p| p.kind)
        .unwrap_or_else(|| state.textbook_preset.spec().document_kind);
    let preset = state.textbook_preset;
    let concurrency = state.extract_concurrency.clamp(1, 3);
    let resolved_prompt = KnowledgePromptTemplates::resolve_from_settings_map(
        &settings.extraction_prompts,
        &proj.target_lang,
        &proj.source_lang,
        doc_kind,
    );

    if trigger_ai_classify {
        let sample: String = proj
            .chapters
            .iter()
            .take(2)
            .map(|c| c.markdown.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        let client = Arc::clone(ai_client);
        let cfg = ai_cfg.clone();
        let target_lang = proj.target_lang.clone();
        let source_lang = proj.source_lang.clone();
        let tx = state.tx.clone();
        let ctx_c = ctx.clone();
        state.cancel_flag.store(false, Ordering::Relaxed);
        let cancel = Arc::clone(&state.cancel_flag);
        state.busy = true;
        state.busy_label = "AI 识别教材体裁中...".to_string();
        rt.spawn(async move {
            match classify_document_with_ai(
                &client,
                &cfg,
                &target_lang,
                &source_lang,
                &sample,
                Some(&cancel),
            )
            .await
            {
                Ok(prof) => {
                    let _ = tx.send(WorkshopEvent::DocumentClassified(prof));
                }
                Err(e) => {
                    let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                }
            }
            ctx_c.request_repaint();
        });
    } else if trigger_batch_all {
        let chapters: Vec<_> = proj
            .chapters
            .iter()
            .filter(|c| state.chapter_keep.contains(&c.idx))
            .cloned()
            .collect();
        let client = Arc::clone(ai_client);
        let cfg = ai_cfg.clone();
        let tx = state.tx.clone();
        let ctx_c = ctx.clone();
        let t_lang = proj.target_lang.clone();
        let s_lang = proj.source_lang.clone();
        state.cancel_flag.store(false, Ordering::Relaxed);
        state.batch_errors.clear();
        let cancel = Arc::clone(&state.cancel_flag);
        state.busy = true;
        state.busy_label = format!("并发抽取 [0/{}] (并发 {concurrency})...", chapters.len());
        rt.spawn(async move {
            let total = chapters.len();
            let started = Instant::now();
            let ectx = ExtractionContext {
                target_lang: &t_lang,
                source_lang: &s_lang,
                doc_kind,
                custom_prompt: Some(&resolved_prompt),
            };
            let (rtx, rrx) =
                mpsc::channel::<(usize, Result<(Vec<KnowledgeItem>, bool), String>)>();
            let tx_stream = tx.clone();
            let ctx_stream = ctx_c.clone();
            let bridge = std::thread::spawn(move || {
                let mut done = 0usize;
                let mut total_items = 0usize;
                let mut error_count = 0usize;
                while let Ok((ch_idx, res)) = rrx.recv() {
                    done += 1;
                    let avg = started.elapsed().as_secs_f64() / (done.max(1) as f64);
                    let eta_secs = ((total.saturating_sub(done)) as f64 * avg).round() as u64;
                    match res {
                        Ok((items, _)) => {
                            total_items += items.len();
                            let _ = tx_stream.send(WorkshopEvent::BatchChapterDone {
                                chapter_idx: ch_idx,
                                done,
                                total,
                                eta_secs,
                                items,
                            });
                        }
                        Err(err) => {
                            error_count += 1;
                            let _ = tx_stream.send(WorkshopEvent::BatchChapterError {
                                chapter_idx: ch_idx,
                                done,
                                total,
                                error: err,
                            });
                        }
                    }
                    ctx_stream.request_repaint();
                }
                (total_items, error_count)
            });
            let _results = extract_chapters_concurrent_with_progress(
                &client,
                &cfg,
                &chapters,
                &ectx,
                preset,
                concurrency,
                Some(&cancel),
                Some(rtx),
            )
            .await;
            let (total_items, error_count) = bridge.join().unwrap_or((0, 0));
            let _ = tx.send(WorkshopEvent::BatchAllDone {
                total,
                total_items,
                error_count,
            });
            ctx_c.request_repaint();
        });
    } else if let Some(ch_idx) = trigger_extract {
        if let Some(ch) = proj.chapters.iter().find(|c| c.idx == ch_idx).cloned() {
            let client = Arc::clone(ai_client);
            let cfg = ai_cfg.clone();
            let tx = state.tx.clone();
            let ctx_c = ctx.clone();
            let t_lang = proj.target_lang.clone();
            let s_lang = proj.source_lang.clone();
            state.cancel_flag.store(false, Ordering::Relaxed);
            let cancel = Arc::clone(&state.cancel_flag);
            state.busy = true;
            state.busy_label = format!("正在抽取第 {ch_idx} 章 ({})...", preset.spec().label);
            rt.spawn(async move {
                let ectx = ExtractionContext {
                    target_lang: &t_lang,
                    source_lang: &s_lang,
                    doc_kind,
                    custom_prompt: Some(&resolved_prompt),
                };
                match extract_chapter_knowledge_with_preset(
                    &client,
                    &cfg,
                    &ch,
                    &ectx,
                    preset,
                    Some(&cancel),
                )
                .await
                {
                    Ok((items, cascaded)) => {
                        let _ = tx.send(WorkshopEvent::ChapterExtracted {
                            chapter_idx: ch_idx,
                            items,
                            cascaded,
                        });
                    }
                    Err(e) => {
                        let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                    }
                }
                ctx_c.request_repaint();
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn show_knowledge_stage(
    ctx: &Context,
    ui: &mut Ui,
    store: &CourseStore,
    state: &mut WorkshopState,
    settings: &AppSettings,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
) {
    let Some(proj) = &mut state.active_project else {
        return;
    };

    let eq = analyze_extraction_quality(proj, store.is_loaded().then_some(&store.bundle));
    let pool_counts = count_pool_kinds(&proj.grounded_pool_json());

    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!(
                "知识点审校（总 {}：词 {} / 表达 {} / 语法 {} · 已勾选 {}）",
                eq.total_items,
                eq.vocab_count,
                eq.expression_count,
                eq.grammar_count,
                pool_counts.total
            ))
            .strong(),
        );
        if ui.small_button("全选").clicked() {
            for k in &mut proj.knowledge {
                k.selected = true;
            }
        }
        if ui.small_button("清空勾选").clicked() {
            for k in &mut proj.knowledge {
                k.selected = false;
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("带着勾选池去生成草稿 →").clicked() {
                proj.stage = WorkshopStage::Draft;
                let _ = proj.save_to_dir(&state.projects_root);
            }
        });
    });

    // Per-chapter extraction quality scores & diagnostics
    if eq.missing_translation > 0
        || eq.duplicate_terms > 0
        || eq.cjk_leakage_count > 0
        || !eq.course_collisions.is_empty()
    {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    WARN_AMBER,
                    format!(
                        "⚠ 抽取质检：缺释义 {} · 重复词 {} · 语言混入 {} · 与课程释义冲突 {}",
                        eq.missing_translation,
                        eq.duplicate_terms,
                        eq.cjk_leakage_count,
                        eq.course_collisions.len()
                    ),
                );
                for col in eq.course_collisions.iter().take(3) {
                    ui.weak(format!("· {col}"));
                }
            });
        });
    }

    let mut targeted_reextract: Option<&'static str> = None;
    let mut trigger_quality_reextract: Option<(usize, Vec<String>)> = None;
    if !proj.chapters.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.label("操作章节:");
            let cur_title = proj
                .chapters
                .iter()
                .find(|c| c.idx == state.selected_chapter_idx)
                .map(|c| format!("Ch.{} {}", c.idx, c.title))
                .unwrap_or_else(|| format!("Ch.{}", state.selected_chapter_idx));
            ComboBox::from_id_salt("ws_kn_ch_sel")
                .selected_text(cur_title)
                .width(180.0)
                .show_ui(ui, |ui| {
                    for ch in &proj.chapters {
                        ui.selectable_value(
                            &mut state.selected_chapter_idx,
                            ch.idx,
                            format!("Ch.{} {}", ch.idx, ch.title),
                        );
                    }
                });
            if let Some(cs) = eq
                .chapter_scores
                .iter()
                .find(|s| s.chapter_idx == state.selected_chapter_idx)
            {
                let mean = (cs.coverage + cs.duplicate_rate + cs.consistency + cs.cjk_leakage) / 4.0;
                let col = if mean >= 0.8 {
                    SUCCESS_GREEN
                } else if mean >= 0.6 {
                    WARN_AMBER
                } else {
                    DANGER_RED
                };
                ui.colored_label(
                    col,
                    format!(
                        "本章质检 {:.0}%（覆盖{:.0}%/去重{:.0}%/一致{:.0}%/纯净{:.0}%）",
                        mean * 100.0,
                        cs.coverage * 100.0,
                        cs.duplicate_rate * 100.0,
                        cs.consistency * 100.0,
                        cs.cjk_leakage * 100.0,
                    ),
                );
                if ui
                    .add_enabled(!state.busy, egui::Button::new("🔧 AI 质量回灌重抽本章"))
                    .clicked()
                {
                    trigger_quality_reextract = Some((cs.chapter_idx, cs.issues.clone()));
                }
            }
            for (kind, label) in [
                ("vocab", "➕ 补抽词汇"),
                ("expression", "➕ 补抽表达"),
                ("grammar", "➕ 补抽语法"),
            ] {
                if ui
                    .add_enabled(!state.busy, egui::Button::new(label))
                    .clicked()
                {
                    targeted_reextract = Some(kind);
                }
            }
        });
    }

    // Filter & batch bar
    ui.horizontal_wrapped(|ui| {
        ui.label("🔍 搜索:");
        ui.add(
            TextEdit::singleline(&mut state.knowledge_search)
                .hint_text("词条 / 释义 / 备注...")
                .desired_width(160.0),
        );
        for (k, lbl) in [
            ("all", "全部"),
            ("vocab", "词汇"),
            ("expression", "表达"),
            ("grammar", "语法"),
        ] {
            ui.selectable_value(&mut state.knowledge_kind_filter, k.to_string(), lbl);
        }
        ComboBox::from_id_salt("ws_kn_ch_filter")
            .selected_text(match state.knowledge_chapter_filter {
                Some(i) => format!("仅 Ch.{i}"),
                None => "全部章节".to_string(),
            })
            .width(96.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut state.knowledge_chapter_filter, None, "全部章节");
                for ch in &proj.chapters {
                    ui.selectable_value(
                        &mut state.knowledge_chapter_filter,
                        Some(ch.idx),
                        format!("Ch.{}", ch.idx),
                    );
                }
            });
        if ui.small_button("🗑 批量删除未勾选").clicked() {
            proj.knowledge.retain(|k| k.selected);
            let _ = proj.save_to_dir(&state.projects_root);
        }
    });
    ui.separator();

    let q_lower = state.knowledge_search.trim().to_lowercase();
    let kind_f = state.knowledge_kind_filter.clone();
    let ch_f = state.knowledge_chapter_filter;

    ui.columns(2, |cols| {
        ScrollArea::vertical()
            .id_salt("knowledge_review_scroll")
            .show(&mut cols[0], |ui| {
                let mut rm_idx = None;
                for (i, item) in proj.knowledge.iter_mut().enumerate() {
                    if kind_f != "all" && item.kind != kind_f {
                        continue;
                    }
                    if let Some(cid) = ch_f {
                        if item.chapter_idx != cid {
                            continue;
                        }
                    }
                    if !q_lower.is_empty()
                        && !item.term.to_lowercase().contains(&q_lower)
                        && !item.translation.to_lowercase().contains(&q_lower)
                        && !item.notes.to_lowercase().contains(&q_lower)
                    {
                        continue;
                    }
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut item.selected, "");
                        ui.weak(format!("C{}", item.chapter_idx));
                        ui.colored_label(BRAND_TEAL, format!("[{}]", item.kind));
                        ui.add(TextEdit::singleline(&mut item.term).desired_width(105.0));
                        ui.add(TextEdit::singleline(&mut item.translation).desired_width(105.0));
                        ui.add(
                            TextEdit::singleline(&mut item.notes)
                                .hint_text("发音/标签备注")
                                .desired_width(88.0),
                        );
                        if ui.small_button("🗑").clicked() {
                            rm_idx = Some(i);
                        }
                    });
                }
                if let Some(i) = rm_idx {
                    proj.knowledge.remove(i);
                }
            });

        cols[1].horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "🫧 互动气泡池 (词 {} · 表达 {} · 语法 {} · 已聚焦 {})",
                    pool_counts.vocab,
                    pool_counts.expressions,
                    pool_counts.grammar,
                    state.focus_item_ids.len()
                ))
                .strong()
                .color(BRAND_TEAL),
            );
            if !state.focus_item_ids.is_empty() && ui.small_button("清空聚焦").clicked() {
                state.focus_item_ids.clear();
            }
        });
        cols[1].weak("点击任意气泡可加入/移出「③ 草稿」AI Orbit 重点聚焦子集。");
        ScrollArea::vertical()
            .id_salt("knowledge_bubble_scroll")
            .show(&mut cols[1], |ui| {
                ui.horizontal_wrapped(|ui| {
                    for item in proj.knowledge.iter().filter(|k| k.selected).take(200) {
                        let key = if item.id.is_empty() {
                            item.term.clone()
                        } else {
                            item.id.clone()
                        };
                        let focused = state.focus_item_ids.contains(&key);
                        let lbl = if focused {
                            format!("★ {} · {}", item.term, item.translation)
                        } else {
                            format!("{} · {}", item.term, item.translation)
                        };
                        let btn = egui::Button::new(
                            RichText::new(lbl)
                                .small()
                                .color(if focused { Color32::WHITE } else { ui.visuals().text_color() }),
                        )
                        .fill(if focused { BRAND_TEAL } else { ui.visuals().widgets.inactive.bg_fill });
                        if ui.add(btn).clicked() {
                            if focused {
                                state.focus_item_ids.remove(&key);
                            } else {
                                state.focus_item_ids.insert(key);
                            }
                        }
                    }
                });
            });
    });

    if let Some((ch_idx, issues)) = trigger_quality_reextract {
        if let Some(ch) = proj.chapters.iter().find(|c| c.idx == ch_idx).cloned() {
            let cur_items: Vec<KnowledgeItem> = proj
                .knowledge
                .iter()
                .filter(|k| k.chapter_idx == ch_idx)
                .cloned()
                .collect();
            let doc_kind = proj
                .profile
                .as_ref()
                .map(|p| p.kind)
                .unwrap_or(DocumentKind::Textbook);
            let custom = KnowledgePromptTemplates::resolve_from_settings_map(
                &settings.extraction_prompts,
                &proj.target_lang,
                &proj.source_lang,
                doc_kind,
            );
            let client = Arc::clone(ai_client);
            let cfg = ai_cfg.clone();
            let tx = state.tx.clone();
            let ctx_c = ctx.clone();
            let t_lang = proj.target_lang.clone();
            let s_lang = proj.source_lang.clone();
            state.cancel_flag.store(false, Ordering::Relaxed);
            let cancel = Arc::clone(&state.cancel_flag);
            state.busy = true;
            state.busy_label = format!("正在质量回灌重抽 Ch.{ch_idx}...");
            rt.spawn(async move {
                let ectx = ExtractionContext {
                    target_lang: &t_lang,
                    source_lang: &s_lang,
                    doc_kind,
                    custom_prompt: Some(&custom),
                };
                match reextract_chapter_by_quality(
                    &client,
                    &cfg,
                    &ch,
                    &cur_items,
                    &issues,
                    &ectx,
                    Some(&cancel),
                )
                .await
                {
                    Ok(items) => {
                        let _ = tx.send(WorkshopEvent::QualityReextracted {
                            chapter_idx: ch.idx,
                            items,
                        });
                    }
                    Err(e) => {
                        let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                    }
                }
                ctx_c.request_repaint();
            });
        }
    } else if let Some(kind) = targeted_reextract {
        if let Some(ch) = proj
            .chapters
            .iter()
            .find(|c| c.idx == state.selected_chapter_idx)
            .or_else(|| proj.chapters.first())
            .cloned()
        {
            let doc_kind = proj
                .profile
                .as_ref()
                .map(|p| p.kind)
                .unwrap_or(DocumentKind::Textbook);
            let custom = KnowledgePromptTemplates::resolve_from_settings_map(
                &settings.extraction_prompts,
                &proj.target_lang,
                &proj.source_lang,
                doc_kind,
            );
            let client = Arc::clone(ai_client);
            let cfg = ai_cfg.clone();
            let tx = state.tx.clone();
            let ctx_c = ctx.clone();
            let t_lang = proj.target_lang.clone();
            let s_lang = proj.source_lang.clone();
            state.cancel_flag.store(false, Ordering::Relaxed);
            let cancel = Arc::clone(&state.cancel_flag);
            state.busy = true;
            state.busy_label = format!("定向补抽 Ch.{} [{kind}] 中...", ch.idx);
            rt.spawn(async move {
                let ectx = ExtractionContext {
                    target_lang: &t_lang,
                    source_lang: &s_lang,
                    doc_kind,
                    custom_prompt: Some(&custom),
                };
                match reextract_knowledge_targeted(&client, &cfg, &ch, kind, &ectx, Some(&cancel))
                    .await
                {
                    Ok(items) => {
                        let _ = tx.send(WorkshopEvent::TargetedExtracted {
                            chapter_idx: ch.idx,
                            kind: kind.to_string(),
                            items,
                        });
                    }
                    Err(e) => {
                        let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                    }
                }
                ctx_c.request_repaint();
            });
        }
    }
}

fn show_draft_stage(
    ctx: &Context,
    ui: &mut Ui,
    store: &CourseStore,
    state: &mut WorkshopState,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
) -> WorkshopAction {
    let Some(proj) = &mut state.active_project else {
        return WorkshopAction::None;
    };
    let mut action = WorkshopAction::None;
    let genre_label = proj
        .profile
        .as_ref()
        .map(|p| p.kind.label())
        .unwrap_or("教材");
    let pool_counts = count_pool_kinds(&proj.grounded_pool_json());

    let mut trigger_generate = false;
    let mut use_resume = false;
    let ctrl_enter = !state.busy && ctx.input(|i| i.modifiers.command && i.key_pressed(Key::Enter));
    if ctrl_enter {
        trigger_generate = true;
    }

    // Parameter band + PromptTemplateBar + Bubble Pool Popover trigger
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("主题:");
            ui.add(TextEdit::singleline(&mut state.topic).desired_width(160.0));
            ui.label("等级:");
            ui.add(TextEdit::singleline(&mut state.level).desired_width(48.0));
            ui.label("单元:");
            let mut uc = state.unit_count as u32;
            if ui.add(egui::DragValue::new(&mut uc).range(1..=6)).changed() {
                state.unit_count = uc as usize;
            }
            ui.label("课时/单元:");
            let mut lc = state.lessons_per_unit as u32;
            if ui.add(egui::DragValue::new(&mut lc).range(1..=8)).changed() {
                state.lessons_per_unit = lc as usize;
            }
            ui.label("课型:");
            ComboBox::from_id_salt("workshop_tpl_combo")
                .selected_text(&state.template)
                .width(96.0)
                .show_ui(ui, |ui| {
                    for tpl in turna_course_core::TemplateType::ALL {
                        ui.selectable_value(
                            &mut state.template,
                            tpl.as_str().to_string(),
                            format!("{} ({})", tpl.label(), tpl.as_str()),
                        );
                    }
                });
            ui.selectable_value(&mut state.mode, GenerationMode::Fast, "⚡ 快速");
            ui.selectable_value(&mut state.mode, GenerationMode::Refine, "🔬 7步精修");
            if state.mode == GenerationMode::Refine {
                ui.checkbox(&mut state.skip_fix, "跳过精修");
                ui.checkbox(&mut state.skip_explain, "跳过说明");
            }
            if ui
                .small_button(format!(
                    "🫧 气泡池 ({} / 聚焦 {})",
                    pool_counts.total,
                    state.focus_item_ids.len()
                ))
                .clicked()
            {
                state.bubble_popover_open = !state.bubble_popover_open;
            }
            if ui
                .add_enabled(!state.busy, egui::Button::new("🚀 生成章节草稿 (Ctrl+Enter)"))
                .clicked()
            {
                trigger_generate = true;
            }
            if state.resume_state.is_some()
                && ui
                    .add_enabled(!state.busy, egui::Button::new("▶ 从断点继续"))
                    .clicked()
            {
                trigger_generate = true;
                use_resume = true;
            }
        });

        // AiOrbit Focus Chips bar
        if !state.focus_item_ids.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(BRAND_TEAL, RichText::new("🪐 AI Orbit 聚焦:").small().strong());
                let mut rm_focus = None;
                for item in proj.knowledge.iter().filter(|k| {
                    let key = if k.id.is_empty() { &k.term } else { &k.id };
                    state.focus_item_ids.contains(key)
                }) {
                    let key = if item.id.is_empty() {
                        item.term.clone()
                    } else {
                        item.id.clone()
                    };
                    if ui.small_button(format!("★ {} ✕", item.term)).clicked() {
                        rm_focus = Some(key);
                    }
                }
                if let Some(k) = rm_focus {
                    state.focus_item_ids.remove(&k);
                }
            });
        }

        // PromptTemplateBar (`[genre]` + saved templates + delete + 20-entry history)
        ui.horizontal_wrapped(|ui| {
            ui.label("Prompt 模板:");
            let mut del_tpl_id: Option<String> = None;
            ComboBox::from_id_salt("workshop_prompt_tpls")
                .selected_text("选择预设模板...")
                .width(150.0)
                .show_ui(ui, |ui| {
                    for t in &state.prompt_library.templates {
                        ui.horizontal(|ui| {
                            if ui
                                .selectable_label(false, format!("[{}] {}", t.genre, t.name))
                                .clicked()
                            {
                                state.extra_prompt =
                                    PromptLibrary::interpolate(&t.text, genre_label);
                                if let Some(ref lv) = t.level {
                                    state.level = lv.clone();
                                }
                                if let Some(u) = t.units {
                                    state.unit_count = u.clamp(1, 6);
                                }
                                if let Some(lpu) = t.lessons_per_unit {
                                    state.lessons_per_unit = lpu.clamp(1, 8);
                                }
                                if let Some(ref tpl) = t.template {
                                    state.template = tpl.clone();
                                }
                            }
                            if ui.small_button("🗑").on_hover_text("删除此模板").clicked() {
                                del_tpl_id = Some(t.id.clone());
                            }
                        });
                    }
                });
            if let Some(did) = del_tpl_id {
                state.prompt_library.delete_template(&did);
                let _ = state.prompt_library.save(&state.prompt_lib_path);
            }
            if !state.prompt_library.history.is_empty() {
                ComboBox::from_id_salt("workshop_prompt_hist")
                    .selected_text(format!("历史 ({})", state.prompt_library.history.len()))
                    .width(110.0)
                    .show_ui(ui, |ui| {
                        for h in &state.prompt_library.history {
                            let short: String = h.chars().take(36).collect();
                            if ui.selectable_label(false, short).clicked() {
                                state.extra_prompt = h.clone();
                            }
                        }
                    });
            }
            ui.add(
                TextEdit::singleline(&mut state.new_tpl_name)
                    .hint_text("新模板名")
                    .desired_width(90.0),
            );
            if ui.small_button("💾 存为模板").clicked()
                && !state.new_tpl_name.trim().is_empty()
                && !state.extra_prompt.trim().is_empty()
            {
                state.prompt_library.upsert_template(
                    &state.new_tpl_name,
                    genre_label,
                    &state.extra_prompt,
                );
                let _ = state.prompt_library.save(&state.prompt_lib_path);
                state.new_tpl_name.clear();
            }
        });

        ui.horizontal(|ui| {
            ui.label("设计简报:");
            ui.add(
                TextEdit::singleline(&mut state.design_brief)
                    .hint_text("本节核心交际情境、目标受众与语言梯度简报...")
                    .desired_width(f32::INFINITY),
            );
        });
        ui.horizontal(|ui| {
            ui.label("额外要求 (支持 [genre]):");
            ui.add(
                TextEdit::singleline(&mut state.extra_prompt)
                    .hint_text("例如：突出元音和谐、多加听音选词和情景对话...")
                    .desired_width(f32::INFINITY),
            );
        });
    });

    if trigger_generate {
        if !state.extra_prompt.trim().is_empty() {
            state.prompt_library.push_history(&state.extra_prompt);
            let _ = state.prompt_library.save(&state.prompt_lib_path);
        }
        let mut combined_prompt = PromptLibrary::interpolate(&state.extra_prompt, genre_label);
        if !state.design_brief.trim().is_empty() {
            combined_prompt = format!(
                "设计简报：{}\n{}",
                state.design_brief.trim(),
                combined_prompt
            );
        }
        if !state.focus_item_ids.is_empty() {
            let focus_terms: Vec<String> = proj
                .knowledge
                .iter()
                .filter(|k| {
                    let key = if k.id.is_empty() { &k.term } else { &k.id };
                    state.focus_item_ids.contains(key)
                })
                .map(|k| format!("{}({})", k.term, k.translation))
                .collect();
            if !focus_terms.is_empty() {
                combined_prompt.push_str(&format!(
                    "\n重点聚焦词条（必须全部覆盖）：{}",
                    focus_terms.join("、")
                ));
            }
        }
        let existing_course_resources = store.is_loaded().then(|| {
            json!({
                "vocab": &store.bundle.vocab,
                "expressions": &store.bundle.expressions,
                "grammarPoints": &store.bundle.grammar_points,
            })
        });
        let req = DraftGenerationRequest {
            topic: state.topic.clone(),
            level: state.level.clone(),
            unit_count: state.unit_count,
            lessons_per_unit: state.lessons_per_unit,
            template: state.template.clone(),
            mode: state.mode,
            extra_prompt: combined_prompt,
            target_lang: proj.target_lang.clone(),
            grounded_pool: proj.grounded_pool_json(),
            existing_course_resources,
            chat_context: proj.chat_history.clone(),
            skip_fix: state.skip_fix,
            skip_explain: state.skip_explain,
        };
        let mut resume_snap = if use_resume {
            state.resume_state.take().unwrap_or_default()
        } else {
            state.resume_state = None;
            PipelineResumeState::default()
        };
        state.cancel_flag.store(false, Ordering::Relaxed);
        let cancel = Arc::clone(&state.cancel_flag);
        let client = Arc::clone(ai_client);
        let cfg = ai_cfg.clone();
        let tx = state.tx.clone();
        let ctx_c = ctx.clone();
        let (ptx, prx) = mpsc::channel();
        let tx_prog = tx.clone();
        let ctx_prog = ctx.clone();
        std::thread::spawn(move || {
            while let Ok(steps) = prx.recv() {
                let _ = tx_prog.send(WorkshopEvent::PipelineProgress(steps));
                ctx_prog.request_repaint();
            }
        });
        state.busy = true;
        state.busy_label = if use_resume {
            "正在从断点恢复 7 步 AI 流水线...".to_string()
        } else {
            "正在运行 7 步 AI 生成流水线...".to_string()
        };
        rt.spawn(async move {
            match run_generation_pipeline_resumable(
                &client,
                &cfg,
                &req,
                Some(&mut resume_snap),
                Some(&cancel),
                Some(ptx),
            )
            .await
            {
                Ok(res) => {
                    let _ = tx.send(WorkshopEvent::PipelineFinished {
                        steps: res.steps,
                        section_json: res.section_json,
                        quality: res.quality,
                        summary: res.summary,
                        explanation: res.explanation,
                    });
                }
                Err(turna_ai::AiError::Cancelled) => {
                    let _ = tx.send(WorkshopEvent::PipelineCancelled {
                        resume: resume_snap,
                    });
                }
                Err(e) => {
                    let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                }
            }
            ctx_c.request_repaint();
        });
    }

    // Interactive Bubble Pool Popover window
    if state.bubble_popover_open {
        let mut pop_open = state.bubble_popover_open;
        egui::Window::new(format!("🫧 Grounded 气泡池 ({} 项)", pool_counts.total))
            .open(&mut pop_open)
            .default_size([440.0, 280.0])
            .show(ctx, |ui| {
                ui.weak(format!(
                    "词汇 {} · 表达 {} · 语法 {}（点击气泡加入/移除 AI Orbit 重点聚焦）",
                    pool_counts.vocab, pool_counts.expressions, pool_counts.grammar
                ));
                ui.separator();
                ScrollArea::vertical().show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for item in proj.knowledge.iter().filter(|k| k.selected).take(150) {
                            let key = if item.id.is_empty() {
                                item.term.clone()
                            } else {
                                item.id.clone()
                            };
                            let focused = state.focus_item_ids.contains(&key);
                            let btn = egui::Button::new(
                                RichText::new(format!("{} · {}", item.term, item.translation))
                                    .small()
                                    .color(if focused {
                                        Color32::WHITE
                                    } else {
                                        ui.visuals().text_color()
                                    }),
                            )
                            .fill(if focused {
                                BRAND_TEAL
                            } else {
                                ui.visuals().widgets.inactive.bg_fill
                            });
                            if ui.add(btn).clicked() {
                                if focused {
                                    state.focus_item_ids.remove(&key);
                                } else {
                                    state.focus_item_ids.insert(key);
                                }
                            }
                        }
                    });
                });
            });
        state.bubble_popover_open = pop_open;
    }

    // Real-time 7-step Pipeline progress bar + GenerationSummary strip
    if !state.pipeline_steps.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for s in &state.pipeline_steps {
                let (icon, color) = match s.status {
                    StepStatus::Done => ("✓", SUCCESS_GREEN),
                    StepStatus::Running => ("⏳", BRAND_TEAL),
                    StepStatus::Failed => ("✕", DANGER_RED),
                    StepStatus::Skipped => ("–", Color32::GRAY),
                    StepStatus::Pending => ("○", Color32::GRAY),
                };
                ui.colored_label(color, format!("{icon} {} {}", s.label, s.note));
            }
        });
    }
    if let Some(ref sum) = state.last_summary {
        ui.weak(format!(
            "上次生成摘要：{} 单元 · {} 课（空 {}）· {} 题 · 质量 {:.0}% · 校验错误 {} · 耗时 {:.1}s",
            sum.units_count,
            sum.lessons_count,
            sum.empty_lessons,
            sum.items_count,
            sum.quality_mean * 100.0,
            sum.validation_errors,
            sum.elapsed_secs
        ));
    }

    // Collapsible raw Draft JSON editor
    if proj.draft_section_json.is_some() {
        egui::CollapsingHeader::new("📝 原始草稿 JSON 审阅与手改")
            .id_salt("ws_raw_draft_json_hdr")
            .show(ui, |ui| {
                if state.raw_json_buf.is_empty() {
                    if let Some(ref d) = proj.draft_section_json {
                        state.raw_json_buf = serde_json::to_string_pretty(d).unwrap_or_default();
                    }
                }
                ui.horizontal(|ui| {
                    if ui.small_button("🔄 从草稿重载").clicked() {
                        if let Some(ref d) = proj.draft_section_json {
                            state.raw_json_buf =
                                serde_json::to_string_pretty(d).unwrap_or_default();
                        }
                    }
                    if ui.small_button("✅ 解析并写回草稿").clicked() {
                        match serde_json::from_str::<Value>(&state.raw_json_buf) {
                            Ok(val) => {
                                proj.set_draft_preserving_previous(val);
                                let _ = proj.save_to_dir(&state.projects_root);
                                state.status_notice =
                                    Some(("已手改并写回草稿 JSON".to_string(), false));
                            }
                            Err(e) => {
                                state.status_notice =
                                    Some((format!("JSON 解析失败: {e}"), true));
                            }
                        }
                    }
                });
                ScrollArea::vertical()
                    .id_salt("ws_raw_json_scroll")
                    .max_height(150.0)
                    .show(ui, |ui| {
                        ui.add(
                            TextEdit::multiline(&mut state.raw_json_buf)
                                .code_editor()
                                .desired_width(f32::INFINITY),
                        );
                    });
            });
    }

    ui.separator();

    // Streaming chat area + Expand button
    ui.horizontal(|ui| {
        ui.weak("AI 教研共创对话（支持附带多图/文档、Enter 发送、对话共识自动注入草稿生成）：");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("⛶ 放大交互对话").clicked() {
                state.chat_expanded = true;
            }
        });
    });

    let p = crate::theme::palette(ui.ctx());
    ScrollArea::vertical()
        .max_height(210.0)
        .id_salt("workshop_chat_scroll")
        .show(ui, |ui| {
            render_chat_messages(ui, &proj.chat_history, &state.streaming_reply, &p);
        });

    let mut trigger_chat_send = false;

    // Interactive ChatExpand full modal (with live input + send!)
    if state.chat_expanded {
        let mut exp_open = state.chat_expanded;
        egui::Window::new("💬 教研共创对话（全屏交互视图）")
            .open(&mut exp_open)
            .default_size([760.0, 560.0])
            .resizable(true)
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .id_salt("workshop_chat_expanded_scroll")
                    .max_height(440.0)
                    .show(ui, |ui| {
                        render_chat_messages(ui, &proj.chat_history, &state.streaming_reply, &p);
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    let resp = ui.add(
                        TextEdit::singleline(&mut state.chat_input)
                            .hint_text("输入消息并按 Enter 发送...")
                            .desired_width(ui.available_width() - 72.0),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if (enter
                        || ui
                            .add_enabled(
                                !state.busy
                                    && (!state.chat_input.trim().is_empty()
                                        || !state.attachments.is_empty()),
                                egui::Button::new("发送"),
                            )
                            .clicked())
                        && !state.busy
                    {
                        trigger_chat_send = true;
                    }
                });
            });
        state.chat_expanded = exp_open;
    }

    // AttachmentBar (images -> base64 multimodal + preview + OCR, documents -> extracted text up to 12k chars, cap 50)
    ui.horizontal_wrapped(|ui| {
        if ui.small_button("📎 添加图片/文档附件").clicked() {
            if state.attachments.len() >= MAX_ATTACHMENTS {
                state.status_notice = Some((
                    format!("附件已达上限 {MAX_ATTACHMENTS} 个，请先移除部分附件。"),
                    true,
                ));
            } else if let Some(path) = rfd::FileDialog::new()
                .add_filter(
                    "图片或文档",
                    &[
                        "png", "jpg", "jpeg", "webp", "gif", "bmp", "pdf", "doc", "docx", "md",
                        "txt", "csv", "json",
                    ],
                )
                .pick_file()
            {
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("file")
                    .to_string();
                let ext = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if ATTACHMENT_IMAGE_EXTS.contains(&ext.as_str()) {
                    if let Ok(bytes) = std::fs::read(&path) {
                        let mime = match ext.as_str() {
                            "jpg" | "jpeg" => "image/jpeg",
                            "webp" => "image/webp",
                            "gif" => "image/gif",
                            "bmp" => "image/bmp",
                            _ => "image/png",
                        };
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                        state.attachments.push(WorkshopAttachment {
                            name,
                            is_image: true,
                            data_url_or_text: format!("data:{mime};base64,{b64}"),
                            source_path: Some(path),
                        });
                    }
                } else if let Ok(txt) = load_source_text(&path) {
                    let excerpt: String = txt.chars().take(MAX_ATTACHMENT_TEXT_CHARS).collect();
                    state.attachments.push(WorkshopAttachment {
                        name,
                        is_image: false,
                        data_url_or_text: excerpt,
                        source_path: Some(path),
                    });
                }
            }
        }
        let mut rm_att = None;
        for (i, att) in state.attachments.iter().enumerate() {
            let icon = if att.is_image { "🖼" } else { "📄" };
            if ui
                .small_button(format!("{icon} {}", att.name))
                .on_hover_text("点击预览附件")
                .clicked()
            {
                state.preview_attachment_idx = Some(i);
            }
            if att.is_image {
                if let Some(ref sp) = att.source_path {
                    if ui
                        .small_button("OCR")
                        .on_hover_text("对此图片执行本地离线 OCR 识别")
                        .clicked()
                    {
                        action = WorkshopAction::TriggerOcrFile(sp.clone());
                    }
                }
            }
            if ui.small_button("✕").clicked() {
                rm_att = Some(i);
            }
        }
        if let Some(i) = rm_att {
            state.attachments.remove(i);
            if state.preview_attachment_idx == Some(i) {
                state.preview_attachment_idx = None;
            }
        }
    });

    // Attachment preview modal
    if let Some(aidx) = state.preview_attachment_idx {
        if let Some(att) = state.attachments.get(aidx).cloned() {
            let mut open = true;
            egui::Window::new(format!("📎 附件预览：{}", att.name))
                .open(&mut open)
                .default_size([520.0, 380.0])
                .resizable(true)
                .show(ctx, |ui| {
                    if att.is_image {
                        if let Some(ref sp) = att.source_path {
                            let uri = crate::media_player::path_to_file_uri_encoded(
                                &crate::media_player::normalize_os_path_str(sp),
                            );
                            ui.add(
                                egui::Image::new(uri)
                                    .max_size(egui::vec2(480.0, 300.0))
                                    .maintain_aspect_ratio(true),
                            );
                            if ui.button("📄 对此图运行离线 OCR").clicked() {
                                action = WorkshopAction::TriggerOcrFile(sp.clone());
                            }
                        } else {
                            ui.weak("已编码为 Base64 多模态图片附件，发送时将随对话传给视觉模型。");
                        }
                    } else {
                        ScrollArea::vertical().show(ui, |ui| {
                            ui.label(&att.data_url_or_text);
                        });
                    }
                });
            if !open {
                state.preview_attachment_idx = None;
            }
        }
    }

    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let send_clicked = ui
                .add_enabled(
                    !state.busy
                        && (!state.chat_input.trim().is_empty() || !state.attachments.is_empty()),
                    egui::Button::new("发送"),
                )
                .clicked();
            let input_resp = ui.add(
                TextEdit::singleline(&mut state.chat_input)
                    .hint_text("和 AI 对话讨论教学设计、例句、粘贴教材图片或文档（Enter 发送）...")
                    .desired_width(f32::INFINITY),
            );
            let enter_send = input_resp.lost_focus()
                && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.command);
            if (send_clicked || enter_send)
                && !state.busy
                && (!state.chat_input.trim().is_empty() || !state.attachments.is_empty())
            {
                trigger_chat_send = true;
            }
        });
    });

    if trigger_chat_send
        && !state.busy
        && (!state.chat_input.trim().is_empty() || !state.attachments.is_empty())
    {
        let mut text = std::mem::take(&mut state.chat_input);
        let atts = std::mem::take(&mut state.attachments);
        let mut image_urls = Vec::new();
        for a in atts {
            if a.is_image {
                image_urls.push(a.data_url_or_text);
                text.push_str(&format!("\n[附带图片: {}]", a.name));
            } else {
                text.push_str(&format!("\n[附带文档 {}]:\n{}\n", a.name, a.data_url_or_text));
            }
        }
        let sys_prompt = format!(
            "你是 Turna 教研助手，正在与老师共同设计「{}」（语言：{}，CEFR：{}）章节课程。回答简洁具体，聚焦教学目标、例句与题型编排。",
            state.topic, proj.target_lang, state.level
        );
        let has_images = !image_urls.is_empty();
        if has_images {
            let mut parts = vec![ContentPart::Text { text: text.clone() }];
            for url in image_urls {
                parts.push(ContentPart::ImageUrl { url });
            }
            proj.chat_history.push(ChatMessage::user_multimodal(parts));
        } else {
            proj.chat_history.push(ChatMessage::user(text.clone()));
        }
        let mut msgs = vec![ChatMessage::system(&sys_prompt)];
        msgs.extend(proj.chat_history.clone());

        let client = Arc::clone(ai_client);
        let cfg = ai_cfg.clone();
        let tx = state.tx.clone();
        let ctx_c = ctx.clone();
        state.cancel_flag.store(false, Ordering::Relaxed);
        let cancel = Arc::clone(&state.cancel_flag);
        state.busy = true;
        state.busy_label = if !has_images {
            "AI 回复中...".to_string()
        } else {
            "AI 多模态识图回复中（保留完整上下文）...".to_string()
        };
        rt.spawn(async move {
            let res = if has_images {
                match client
                    .chat_multimodal_messages(&cfg, &msgs, Some(&cancel))
                    .await
                {
                    Ok(reply) => {
                        let _ = tx.send(WorkshopEvent::ChatDelta(reply));
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            } else {
                let tx_delta = tx.clone();
                let ctx_delta = ctx_c.clone();
                client
                    .chat_stream(&cfg, ModelRole::Chat, &msgs, Some(&cancel), |chunk| {
                        let _ = tx_delta.send(WorkshopEvent::ChatDelta(chunk.to_string()));
                        ctx_delta.request_repaint();
                    })
                    .await
                    .map(|_| ())
            };
            match res {
                Ok(()) => {
                    let _ = tx.send(WorkshopEvent::ChatDone);
                }
                Err(e) => {
                    let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                }
            }
            ctx_c.request_repaint();
        });
    }

    let _ = Modifiers::COMMAND;
    action
}

fn render_chat_messages(
    ui: &mut Ui,
    history: &[ChatMessage],
    streaming_reply: &str,
    p: &crate::theme::TurnaPalette,
) {
    for m in history {
        let is_user = m.role == "user";
        let (fill, stroke, title) = if is_user {
            (p.accent_subtle, p.accent, "你")
        } else {
            (p.bg_elevated, p.border_subtle, "Turna AI")
        };
        egui::Frame::new()
            .fill(fill)
            .stroke(egui::Stroke::new(1.0_f32, stroke))
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(title)
                        .size(11.5)
                        .strong()
                        .color(if is_user {
                            p.accent_text
                        } else {
                            p.text_secondary
                        }),
                );
                ui.label(&m.content);
            });
        ui.add_space(6.0);
    }
    if !streaming_reply.is_empty() {
        egui::Frame::new()
            .fill(p.bg_elevated)
            .stroke(egui::Stroke::new(1.0_f32, p.accent))
            .corner_radius(egui::CornerRadius::same(8))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Turna AI · 生成中...")
                        .size(11.5)
                        .strong()
                        .color(p.accent_text),
                );
                ui.label(streaming_reply);
            });
    }
}

#[allow(clippy::too_many_arguments)]
fn show_import_stage(
    ctx: &Context,
    ui: &mut Ui,
    store: &mut CourseStore,
    state: &mut WorkshopState,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
) -> WorkshopAction {
    // Handle Stage 4 three-color Diff confirmation modal BEFORE borrowing active_project
    match show_diff_view_dialog(ctx, &mut state.stage4_diff_state) {
        DiffDialogOutcome::Applied => {
            if let Some((after_sec, notice)) = state.pending_stage4_update.take() {
                if let Ok(v) = serde_json::to_value(&after_sec) {
                    state.last_quality = Some(score_section_quality(&after_sec));
                    if let Some(proj) = &mut state.active_project {
                        proj.set_draft_preserving_previous(v);
                        let _ = proj.save_to_dir(&state.projects_root);
                    }
                    state.status_notice = Some((notice, false));
                }
            }
        }
        DiffDialogOutcome::Cancelled => {
            state.pending_stage4_update = None;
        }
        DiffDialogOutcome::None => {}
    }

    let Some(proj) = &state.active_project else {
        return WorkshopAction::None;
    };
    let mut action = WorkshopAction::None;

    // Allow bulk chapter import directly even when no single AI draft exists
    let has_chapters = !proj.chapters.is_empty();
    let proj_snapshot = proj.clone();
    let Some(draft_val) = proj.draft_section_json.clone() else {
        ui.weak("尚未生成 AI 章节草稿，请先在「③ 草稿」阶段生成章节 JSON。");
        if has_chapters && store.is_loaded() {
            ui.add_space(6.0);
            if let Some(act) = render_bulk_import_controls(ui, store, state, &proj_snapshot) {
                action = act;
            }
        }
        return action;
    };
    let pool_json = proj.grounded_pool_json();
    let target_lang = proj.target_lang.clone();
    let source_lang = proj.source_lang.clone();
    let has_prev_draft = proj.previous_draft_json.is_some();

    let mut trigger_regen_unit: Option<(Section, String)> = None;
    let mut trigger_regen_lesson: Option<(Section, String, String)> = None;
    let mut trigger_ai_fix_val: Option<Section> = None;
    let mut trigger_ai_fix_quality: Option<(Section, String)> = None;
    let mut trigger_clean_stubs: Option<Section> = None;
    let mut do_restore_prev = false;

    // Stage 4 action toolbar
    if let Ok(sec) = parse_section_draft(&draft_val) {
        let hygiene = probe_section_hygiene(&sec);
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("🌐 网页预览草稿").clicked() {
                if store.bundle.sections.iter().any(|s| s.id == sec.id) {
                    action = WorkshopAction::OpenWebPreview(sec.id.clone());
                } else {
                    let html = turna_media::render_section_preview_html_with_vocab(
                        &sec,
                        &target_lang,
                        &store.bundle.vocab,
                        false,
                    );
                    let out_path =
                        std::env::temp_dir().join(format!("turna_draft_{}.html", sec.id));
                    if std::fs::write(&out_path, html).is_ok() {
                        let uri = format!(
                            "file:///{}",
                            out_path.to_string_lossy().replace('\\', "/")
                        );
                        ctx.open_url(egui::OpenUrl::new_tab(uri));
                    }
                }
            }
            if ui.small_button("🔍 对比同 ID 现有章节").clicked() {
                if let Some(existing) = store.bundle.sections.iter().find(|s| s.id == sec.id) {
                    let rep = diff_sections(existing, &sec);
                    let lines: Vec<String> = rep
                        .entries
                        .iter()
                        .take(60)
                        .map(|e| format!("[{:?}] {} ({}) — {}", e.kind, e.label, e.id, e.detail))
                        .collect();
                    state.draft_diff_modal = Some(if lines.is_empty() {
                        "与现有章节完全一致，无差异。".to_string()
                    } else {
                        lines.join("\n")
                    });
                } else {
                    state.draft_diff_modal = Some(format!(
                        "当前课程中尚无同 ID 章节 `{}`，将作为全新章节导入。",
                        sec.id
                    ));
                }
            }
            if ui
                .add_enabled(!state.busy, egui::Button::new("🔧 AI 修正校验错误"))
                .clicked()
            {
                trigger_ai_fix_val = Some(sec.clone());
            }
            if ui
                .add_enabled(!state.busy, egui::Button::new("✨ AI 质量精修"))
                .clicked()
            {
                let q = score_section_quality(&sec);
                let hints: Vec<String> = q
                    .dimensions
                    .iter()
                    .filter_map(|d| d.fix_hint.as_ref().map(|h| format!("[{}] {}", d.label, h)))
                    .collect();
                trigger_ai_fix_quality = Some((
                    sec.clone(),
                    if hints.is_empty() {
                        "提升整体题型多样性、干扰项质量与例句地道性".to_string()
                    } else {
                        hints.join("；")
                    },
                ));
            }
            let stub_cnt = hygiene.placeholder_count + hygiene.needs_review_count;
            if stub_cnt > 0
                && ui
                    .add_enabled(
                        !state.busy,
                        egui::Button::new(format!("🧹 清待补 ({stub_cnt})")),
                    )
                    .clicked()
            {
                trigger_clean_stubs = Some(sec.clone());
            }
            if has_prev_draft && ui.small_button("↩ 恢复上一版草稿").clicked() {
                do_restore_prev = true;
            }
            if let Some(ref imported) = state.last_imported_node {
                if ui.small_button("🎓 去教师模式试做").clicked() {
                    action = WorkshopAction::JumpToTeacher(imported.clone());
                }
            }
        });
        ui.weak(format!("资源卫生探针：{}", format_hygiene_line(&hygiene)));
        if let Some(ref sum) = state.last_summary {
            ui.weak(format!(
                "流水线统计：{} 单元 / {} 课（空 {}）/ {} 题 · 校验错误 {} · 耗时 {:.1}s",
                sum.units_count,
                sum.lessons_count,
                sum.empty_lessons,
                sum.items_count,
                sum.validation_errors,
                sum.elapsed_secs
            ));
        }
    }

    if let Some(ref diff_txt) = state.draft_diff_modal.clone() {
        let mut open = true;
        egui::Window::new("🔍 草稿结构 Diff 对比")
            .open(&mut open)
            .default_size([600.0, 380.0])
            .show(ctx, |ui| {
                ScrollArea::vertical().show(ui, |ui| {
                    ui.monospace(diff_txt);
                });
            });
        if !open {
            state.draft_diff_modal = None;
        }
    }

    ui.separator();

    ui.columns(2, |cols| {
        // Left: draft outline + Grounded Coverage + 6-dim quality drilldown + local regen
        cols[0].label(RichText::new("📋 质量钻取、覆盖率与局部重生").strong().color(BRAND_TEAL));
        if !state.last_explanation.is_empty() {
            cols[0].label(&state.last_explanation);
            cols[0].separator();
        }
        match parse_section_draft(&draft_val) {
            Ok(sec) => {
                let q = score_section_quality(&sec);
                let cov = compute_draft_coverage(&sec, &pool_json);
                cols[0].colored_label(
                    if q.mean >= 0.7 {
                        SUCCESS_GREEN
                    } else {
                        WARN_AMBER
                    },
                    format!(
                        "6 维均分：{:.0}% · {} 课（空 {}）· {} 种题型",
                        q.mean * 100.0,
                        q.lesson_count,
                        q.empty_lessons,
                        q.unique_interaction_types
                    ),
                );
                if cov.pool_total > 0 {
                    cols[0].label(format!(
                        "Grounded 覆盖率：{}/{} ({:.0}%) · 精准度 {:.0}% · 池外新词 {}",
                        cov.covered_count,
                        cov.pool_total,
                        cov.coverage_ratio * 100.0,
                        cov.draft_precision * 100.0,
                        cov.new_tagged
                    ));
                    if !cov.missing_terms.is_empty() {
                        cols[0].weak(format!(
                            "未覆盖词条：{}",
                            cov.missing_terms
                                .iter()
                                .take(8)
                                .cloned()
                                .collect::<Vec<_>>()
                                .join("、")
                        ));
                    }
                }

                // 6-dimension drilldown + unit spiral report
                let spiral = evaluate_unit_spiral(&sec);
                egui::CollapsingHeader::new("6 维明细与教学法提示")
                    .id_salt("stage4_6dim_drill")
                    .show(&mut cols[0], |ui| {
                        for d in &q.dimensions {
                            ui.horizontal_wrapped(|ui| {
                                ui.strong(format!("{}: {:.0}%", d.label, d.score * 100.0));
                                if let Some(ref h) = d.fix_hint {
                                    ui.colored_label(WARN_AMBER, h);
                                }
                            });
                        }
                        if !spiral.unsurfaced.is_empty() {
                            let prev: Vec<String> = spiral
                                .unsurfaced
                                .iter()
                                .take(6)
                                .map(|w| w.term.clone())
                                .collect();
                            ui.colored_label(
                                WARN_AMBER,
                                format!(
                                    "螺旋复现缺口 ({} 词未复现)：{}",
                                    spiral.unsurfaced.len(),
                                    prev.join("、")
                                ),
                            );
                        }
                        for iss in q.issues.iter().take(10) {
                            ui.weak(format!("• [{}] {}", iss.lesson_id, iss.message));
                        }
                    });

                cols[0].horizontal(|ui| {
                    ui.weak("局部重生指令:");
                    ui.add(TextEdit::singleline(&mut state.regen_instruction).desired_width(220.0));
                });
                cols[0].separator();
                ScrollArea::vertical()
                    .max_height(220.0)
                    .id_salt("draft_outline_scroll")
                    .show(&mut cols[0], |ui| {
                        ui.strong(format!("📂 {} ({})", sec.name, sec.id));
                        for u in &sec.units {
                            ui.horizontal(|ui| {
                                ui.label(format!("  📁 {} ({} 课)", u.name, u.lessons.len()));
                                if ui
                                    .add_enabled(!state.busy, egui::Button::new("🔄 重生单元").small())
                                    .clicked()
                                {
                                    trigger_regen_unit = Some((sec.clone(), u.id.clone()));
                                }
                            });
                            for l in &u.lessons {
                                ui.horizontal(|ui| {
                                    ui.weak(format!(
                                        "      📄 {} [{}] ({} 题)",
                                        l.name,
                                        l.template_type().label(),
                                        l.item_count()
                                    ));
                                    if ui
                                        .add_enabled(!state.busy, egui::Button::new("🔄 重生").small())
                                        .clicked()
                                    {
                                        trigger_regen_lesson =
                                            Some((sec.clone(), u.id.clone(), l.id.clone()));
                                    }
                                });
                            }
                        }
                    });
            }
            Err(e) => {
                cols[0].colored_label(DANGER_RED, format!("草稿 JSON 结构异常：{e}"));
            }
        }

        // Right: Mutually-exclusive 3-way ImportTargetMode + validate_section_for_merge + bulk import
        cols[1].label(RichText::new("🔀 幂等合并目标与导入").strong().color(BRAND_TEAL));
        cols[1].horizontal_wrapped(|ui| {
            ui.radio_value(
                &mut state.import_target_mode,
                ImportTargetMode::Section,
                "新建 / 合并章节",
            );
            ui.radio_value(
                &mut state.import_target_mode,
                ImportTargetMode::IntoExistingSection,
                "单元并入指定章节",
            );
            ui.radio_value(
                &mut state.import_target_mode,
                ImportTargetMode::IntoExistingUnit,
                "课时并入指定单元",
            );
        });

        if state.import_target_mode != ImportTargetMode::Section && store.is_loaded() {
            if state.target_section_id.is_empty()
                || !store
                    .bundle
                    .sections
                    .iter()
                    .any(|s| s.id == state.target_section_id)
            {
                state.target_section_id = store
                    .bundle
                    .sections
                    .first()
                    .map(|s| s.id.clone())
                    .unwrap_or_default();
            }
            cols[1].horizontal(|ui| {
                ui.label("目标 Section:");
                ComboBox::from_id_salt("ws_target_sec")
                    .selected_text(&state.target_section_id)
                    .show_ui(ui, |ui| {
                        for s in &store.bundle.sections {
                            ui.selectable_value(&mut state.target_section_id, s.id.clone(), &s.name);
                        }
                    });
            });
            if state.import_target_mode == ImportTargetMode::IntoExistingUnit {
                let units_for_sec: Vec<(String, String)> = store
                    .bundle
                    .sections
                    .iter()
                    .find(|s| s.id == state.target_section_id)
                    .map(|s| {
                        s.units
                            .iter()
                            .map(|u| (u.id.clone(), u.name.clone()))
                            .collect()
                    })
                    .unwrap_or_default();
                if !units_for_sec.iter().any(|(id, _)| id == &state.target_unit_id) {
                    state.target_unit_id = units_for_sec
                        .first()
                        .map(|(id, _)| id.clone())
                        .unwrap_or_default();
                }
                cols[1].horizontal(|ui| {
                    ui.label("目标 Unit:");
                    ComboBox::from_id_salt("ws_target_unit")
                        .selected_text(&state.target_unit_id)
                        .show_ui(ui, |ui| {
                            for (uid, uname) in &units_for_sec {
                                ui.selectable_value(&mut state.target_unit_id, uid.clone(), uname);
                            }
                        });
                });
            }
            cols[1].horizontal(|ui| {
                ui.label("同 ID 策略:");
                ui.selectable_value(
                    &mut state.import_strategy,
                    ImportStrategy::MergeSkipExisting,
                    "跳过已有",
                );
                ui.selectable_value(
                    &mut state.import_strategy,
                    ImportStrategy::MergeOverwriteExisting,
                    "覆盖已有",
                );
            });
        } else {
            cols[1].radio_value(
                &mut state.import_strategy,
                ImportStrategy::AppendAsNew,
                "作为新 Section 追加（冲突 ID 自动改写）",
            );
            cols[1].radio_value(
                &mut state.import_strategy,
                ImportStrategy::SkipExisting,
                "跳过已存在 Section（若同 ID 已存在则忽略）",
            );
            cols[1].radio_value(
                &mut state.import_strategy,
                ImportStrategy::MergeSkipExisting,
                "并入同 ID Section（跳过已有 Unit/Lesson）",
            );
            cols[1].radio_value(
                &mut state.import_strategy,
                ImportStrategy::MergeOverwriteExisting,
                "并入同 ID Section（覆盖同 ID Unit/Lesson）",
            );
            cols[1].radio_value(
                &mut state.import_strategy,
                ImportStrategy::ForceReplace,
                "整节强制替换（覆盖同 ID Section）",
            );
        }
        cols[1].separator();

        if !store.is_loaded() {
            cols[1].colored_label(WARN_AMBER, "请先在主窗口打开或新建一个课程目录，再执行导入。");
        } else if let Ok(mut sec) = parse_section_draft(&draft_val) {
            let overwrite = state.import_strategy == ImportStrategy::MergeOverwriteExisting;
            match state.import_target_mode {
                ImportTargetMode::IntoExistingUnit => {
                    let lesson_cnt: usize = sec.units.iter().map(|u| u.lessons.len()).sum();
                    cols[1].label(format!(
                        "将提取草稿中的 {lesson_cnt} 节课时并追加至 `{}` / `{}`，并自动合并内嵌词汇/表达/语法。",
                        state.target_section_id, state.target_unit_id
                    ));
                    cols[1].add_space(6.0);
                    if cols[1]
                        .add_enabled(
                            !state.target_section_id.is_empty() && !state.target_unit_id.is_empty(),
                            egui::Button::new("✅ 导入课时至目标 Unit (支持 Ctrl+Z 撤销)"),
                        )
                        .clicked()
                    {
                        let (v_add, e_add, g_add) =
                            merge_section_resources_into_bundle(&mut store.bundle, &mut sec);
                        let (added, replaced) = apply_lessons_into_unit(
                            store,
                            &state.target_section_id,
                            &state.target_unit_id,
                            sec,
                            overwrite,
                        );
                        let node = SelectedNode::Unit {
                            section_id: state.target_section_id.clone(),
                            unit_id: state.target_unit_id.clone(),
                        };
                        state.last_imported_node = Some(node.clone());
                        state.status_notice = Some((
                            format!(
                                "已导入 +{added}/覆{replaced} 节课时到 `{}`，并合入资源（词+{v_add} 表达+{e_add} 语法+{g_add}）",
                                state.target_unit_id
                            ),
                            false,
                        ));
                        action = WorkshopAction::JumpToEditor(node);
                    }
                }
                ImportTargetMode::IntoExistingSection => {
                    let unit_cnt = sec.units.len();
                    cols[1].label(format!(
                        "将提取草稿中的 {unit_cnt} 个单元并入现有章节 `{}`，并自动合并内嵌词汇/表达/语法。",
                        state.target_section_id
                    ));
                    cols[1].add_space(6.0);
                    if cols[1]
                        .add_enabled(
                            !state.target_section_id.is_empty(),
                            egui::Button::new("✅ 导入单元至目标 Section (支持 Ctrl+Z 撤销)"),
                        )
                        .clicked()
                    {
                        let (v_add, e_add, g_add) =
                            merge_section_resources_into_bundle(&mut store.bundle, &mut sec);
                        let (added_units, replaced_units) = apply_units_into_section(
                            store,
                            &state.target_section_id,
                            sec,
                            overwrite,
                        );
                        let node = SelectedNode::Section(state.target_section_id.clone());
                        state.last_imported_node = Some(node.clone());
                        state.status_notice = Some((
                            format!(
                                "已将单元并入 `{}`（Units +{added_units}/覆{replaced_units}，资源 词+{v_add}/表+{e_add}/语+{g_add}）",
                                state.target_section_id,
                            ),
                            false,
                        ));
                        action = WorkshopAction::JumpToEditor(node);
                    }
                }
                ImportTargetMode::Section => {
                    let preview =
                        preview_section_merge(&store.bundle, &sec, state.import_strategy);
                    let merge_errs = validate_section_for_merge(&store.bundle, &sec, false);
                    cols[1].label(format!(
                        "合并预估：{} | Units +{} / 覆 {} / 跳 {} | Lessons +{} / 覆 {} / 跳 {}",
                        if preview.will_create_section {
                            "新建 Section"
                        } else {
                            "并入已有 Section"
                        },
                        preview.units_added,
                        preview.units_replaced,
                        preview.units_skipped,
                        preview.lessons_added,
                        preview.lessons_replaced,
                        preview.lessons_skipped
                    ));
                    let detailed_plan =
                        build_section_merge_plan(&store.bundle, &sec, state.import_strategy);
                    if detailed_plan.target_section_id.is_some()
                        && (!detailed_plan.unit_plans.is_empty())
                    {
                        egui::CollapsingHeader::new(format!(
                            "🔍 单元 / 课时冲突明细（词+{} 表达+{} 语法+{}）",
                            detailed_plan.words_to_add,
                            detailed_plan.expressions_to_add,
                            detailed_plan.grammar_to_add
                        ))
                        .id_salt("workshop_unit_lesson_conflict_plan")
                        .show(&mut cols[1], |ui| {
                            let badge = |act: MergeItemAction| -> (&'static str, Color32) {
                                match act {
                                    MergeItemAction::Add => ("新增", SUCCESS_GREEN),
                                    MergeItemAction::Replace => ("覆盖", WARN_AMBER),
                                    MergeItemAction::Skip => ("跳过", Color32::GRAY),
                                }
                            };
                            for up in &detailed_plan.unit_plans {
                                let (ulbl, ucol) = badge(up.action);
                                ui.horizontal(|ui| {
                                    ui.colored_label(ucol, format!("[{ulbl}]"));
                                    ui.strong(format!("{} ({})", up.unit_name, up.unit_id));
                                });
                                for lp in &up.lesson_plans {
                                    let (llbl, lcol) = badge(lp.action);
                                    ui.horizontal(|ui| {
                                        ui.add_space(16.0);
                                        ui.colored_label(lcol, format!("[{llbl}]"));
                                        ui.weak(format!("{} ({})", lp.lesson_name, lp.lesson_id));
                                    });
                                }
                            }
                        });
                    }
                    if !merge_errs.is_empty() {
                        cols[1].colored_label(
                            WARN_AMBER,
                            format!(
                                "⚠ 合并前校验发现 {} 项问题（如：{}）",
                                merge_errs.len(),
                                merge_errs[0]
                            ),
                        );
                    }
                    cols[1].add_space(6.0);
                    if cols[1]
                        .button("✅ 确认导入到当前课程并合并内嵌资源 (支持 Ctrl+Z 撤销)")
                        .clicked()
                    {
                        let (v_add, e_add, g_add) =
                            merge_section_resources_into_bundle(&mut store.bundle, &mut sec);
                        let (sid, _) = apply_section_merge(store, sec, state.import_strategy);
                        let node = SelectedNode::Section(sid.clone());
                        state.last_imported_node = Some(node.clone());
                        state.status_notice = Some((
                            format!(
                                "已导入章节 `{sid}` 并合入资源（词+{v_add} 表达+{e_add} 语法+{g_add}），可点击「🎓 去教师模式试做」或 Ctrl+S 保存。"
                            ),
                            false,
                        ));
                        action = WorkshopAction::JumpToEditor(node);
                    }
                }
            }

            if has_chapters {
                cols[1].add_space(6.0);
                cols[1].separator();
                if let Some(act) = render_bulk_import_controls(&mut cols[1], store, state, &proj_snapshot) {
                    action = act;
                }
            }
        }
    });

    // Dispatch async Stage 4 operations (all propose via three-color Diff modal before applying!)
    if do_restore_prev {
        if let Some(proj) = &mut state.active_project {
            if proj.restore_previous_draft() {
                let _ = proj.save_to_dir(&state.projects_root);
                state.status_notice = Some(("已恢复上一版草稿".to_string(), false));
            }
        }
    } else if let Some(mut sec) = trigger_clean_stubs {
        let before = sec.clone();
        let client = Arc::clone(ai_client);
        let cfg = ai_cfg.clone();
        let tx = state.tx.clone();
        let ctx_c = ctx.clone();
        state.cancel_flag.store(false, Ordering::Relaxed);
        let cancel = Arc::clone(&state.cancel_flag);
        state.busy = true;
        state.busy_label = "AI 清待补中（补全 [待补]/needs-review 条目）...".to_string();
        rt.spawn(async move {
            match ai_fill_needs_review(
                &client,
                &cfg,
                &mut sec,
                &target_lang,
                &source_lang,
                Some(&cancel),
            )
            .await
            {
                Ok(n) => {
                    let _ = tx.send(WorkshopEvent::DraftUpdateProposed {
                        before,
                        after: sec,
                        notice: format!("AI 已补全 {n} 条 [待补]/needs-review 资源"),
                    });
                }
                Err(e) => {
                    let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                }
            }
            ctx_c.request_repaint();
        });
    } else if let Some((sec, uid)) = trigger_regen_unit {
        let before = sec.clone();
        let client = Arc::clone(ai_client);
        let cfg = ai_cfg.clone();
        let tx = state.tx.clone();
        let ctx_c = ctx.clone();
        let instr = state.regen_instruction.clone();
        state.cancel_flag.store(false, Ordering::Relaxed);
        let cancel = Arc::clone(&state.cancel_flag);
        state.busy = true;
        state.busy_label = format!("正在局部重生单元 {uid}...");
        rt.spawn(async move {
            match regenerate_unit_in_section(
                &client,
                &cfg,
                &sec,
                &uid,
                &instr,
                &target_lang,
                Some(&cancel),
            )
            .await
            {
                Ok(updated) => {
                    let _ = tx.send(WorkshopEvent::DraftUpdateProposed {
                        before,
                        after: updated,
                        notice: format!("已完成单元 `{uid}` 局部重生（可一键恢复上一版）"),
                    });
                }
                Err(e) => {
                    let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                }
            }
            ctx_c.request_repaint();
        });
    } else if let Some((sec, uid, lid)) = trigger_regen_lesson {
        let before = sec.clone();
        let client = Arc::clone(ai_client);
        let cfg = ai_cfg.clone();
        let tx = state.tx.clone();
        let ctx_c = ctx.clone();
        let instr = state.regen_instruction.clone();
        state.cancel_flag.store(false, Ordering::Relaxed);
        let cancel = Arc::clone(&state.cancel_flag);
        state.busy = true;
        state.busy_label = format!("正在局部重生课时 {lid}...");
        rt.spawn(async move {
            match regenerate_lesson_in_section(
                &client,
                &cfg,
                &sec,
                &uid,
                &lid,
                &instr,
                &target_lang,
                Some(&cancel),
            )
            .await
            {
                Ok(updated) => {
                    let _ = tx.send(WorkshopEvent::DraftUpdateProposed {
                        before,
                        after: updated,
                        notice: format!("已完成课时 `{lid}` 局部重生（可一键恢复上一版）"),
                    });
                }
                Err(e) => {
                    let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                }
            }
            ctx_c.request_repaint();
        });
    } else if let Some(sec) = trigger_ai_fix_val {
        let before = sec.clone();
        let errs = validate_section_with_native(&sec, &target_lang);
        if errs.is_empty() {
            state.status_notice = Some(("✅ 当前草稿已通过原生校验，无需修复".to_string(), false));
        } else {
            let probs: Vec<Problem> = errs
                .into_iter()
                .map(|m| Problem {
                    level: ProblemLevel::Error,
                    path: format!("sections/{}.json", sec.id),
                    message: m,
                })
                .collect();
            let client = Arc::clone(ai_client);
            let cfg = ai_cfg.clone();
            let tx = state.tx.clone();
            let ctx_c = ctx.clone();
            state.cancel_flag.store(false, Ordering::Relaxed);
            let cancel = Arc::clone(&state.cancel_flag);
            state.busy = true;
            state.busy_label = format!("AI 修正草稿 {} 条校验错误...", probs.len());
            rt.spawn(async move {
                match ai_fix_section_problems(
                    &client,
                    &cfg,
                    &sec,
                    &probs,
                    &target_lang,
                    Some(&cancel),
                )
                .await
                {
                    Ok(fixed) => {
                        let _ = tx.send(WorkshopEvent::DraftUpdateProposed {
                            before,
                            after: fixed,
                            notice: "AI 校验错误修复完成".to_string(),
                        });
                    }
                    Err(e) => {
                        let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                    }
                }
                ctx_c.request_repaint();
            });
        }
    } else if let Some((sec, hints)) = trigger_ai_fix_quality {
        let before = sec.clone();
        let client = Arc::clone(ai_client);
        let cfg = ai_cfg.clone();
        let tx = state.tx.clone();
        let ctx_c = ctx.clone();
        state.cancel_flag.store(false, Ordering::Relaxed);
        let cancel = Arc::clone(&state.cancel_flag);
        state.busy = true;
        state.busy_label = "AI 质量定向精修中...".to_string();
        rt.spawn(async move {
            match ai_edit_section(&client, &cfg, &sec, &hints, &target_lang, Some(&cancel)).await {
                Ok(fixed) => {
                    let _ = tx.send(WorkshopEvent::DraftUpdateProposed {
                        before,
                        after: fixed,
                        notice: "AI 质量定向精修完成".to_string(),
                    });
                }
                Err(e) => {
                    let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                }
            }
            ctx_c.request_repaint();
        });
    }

    let _ = json!({});
    action
}

fn render_bulk_import_controls(
    ui: &mut Ui,
    store: &mut CourseStore,
    state: &mut WorkshopState,
    proj_snapshot: &TextbookProject,
) -> Option<WorkshopAction> {
    let mut action = None;
    let chap_count = proj_snapshot.chapters.len();
    ui.horizontal(|ui| {
        if ui
            .small_button(if state.show_bulk_preview {
                format!("▾ 隐藏批量预览 ({chap_count} 章)")
            } else {
                format!("▸ 预览批量转换与冲突 ({chap_count} 章)")
            })
            .clicked()
        {
            state.show_bulk_preview = !state.show_bulk_preview;
        }
        if !state.show_bulk_preview
            && ui
                .small_button(format!(
                    "📦 直接批量导入全部 {chap_count} 章（单步 Undo）"
                ))
                .clicked()
        {
            let sections =
                convert_chapters_to_sections(proj_snapshot, &state.level, &state.template);
            let results = apply_bulk_import(store, sections, state.import_strategy);
            if let Some((first_sid, _)) = results.first() {
                let node = SelectedNode::Section(first_sid.clone());
                state.last_imported_node = Some(node.clone());
                state.status_notice = Some((
                    format!(
                        "已批量转换并导入 {} 个教材章节（支持单步 Ctrl+Z 撤销）",
                        results.len()
                    ),
                    false,
                ));
                action = Some(WorkshopAction::JumpToEditor(node));
            }
        }
    });

    if state.show_bulk_preview {
        let sections = convert_chapters_to_sections(proj_snapshot, &state.level, &state.template);
        let plan = plan_bulk_import(&store.bundle, &sections, state.import_strategy);
        let err_cnt = plan.total_errors();
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.label(format!(
                "批量导入预演（{} 章 · 校验问题 {} 项）：",
                plan.items.len(),
                err_cnt
            ));
            ScrollArea::vertical()
                .max_height(150.0)
                .id_salt("workshop_bulk_preview_scroll")
                .show(ui, |ui| {
                    for it in &plan.items {
                        let status = if !it.validation_errors.is_empty() {
                            (DANGER_RED, format!("⚠ {} 错", it.validation_errors.len()))
                        } else if it.preview.will_create_section {
                            (
                                SUCCESS_GREEN,
                                format!("新建 → {}", it.preview.target_section_id),
                            )
                        } else {
                            (
                                WARN_AMBER,
                                format!(
                                    "并入 {} (U+{} / 覆{} / L+{})",
                                    it.preview.target_section_id,
                                    it.preview.units_added,
                                    it.preview.units_replaced,
                                    it.preview.lessons_added
                                ),
                            )
                        };
                        ui.horizontal(|ui| {
                            ui.colored_label(status.0, status.1);
                            ui.label(format!("{} ({})", it.incoming_name, it.incoming_id));
                        });
                    }
                });
            if ui
                .button(format!(
                    "✅ 确认导入全部 {} 章到当前课程（单步 Undo）",
                    sections.len()
                ))
                .clicked()
            {
                let results = apply_bulk_import(store, sections, state.import_strategy);
                if let Some((first_sid, _)) = results.first() {
                    let node = SelectedNode::Section(first_sid.clone());
                    state.last_imported_node = Some(node.clone());
                    state.show_bulk_preview = false;
                    state.status_notice = Some((
                        format!(
                            "已批量转换并导入 {} 个教材章节（支持单步 Ctrl+Z 撤销）",
                            results.len()
                        ),
                        false,
                    ));
                    action = Some(WorkshopAction::JumpToEditor(node));
                }
            }
        });
    }
    action
}
