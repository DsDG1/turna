//! AI Course Workshop: Project Library <-> 4-Stage Canvas (Materials / Knowledge / Draft / Import).
//!
//! Full parity with the retired Python editor & `widgets/workshop_canvas.py`:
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

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use base64::Engine as _;
use egui::{Color32, ComboBox, Context, Key, Modifiers, RichText, ScrollArea, TextEdit, Ui};
use serde_json::{json, Value};
use tokio::runtime::Runtime;
use turna_ai::{
    ai_edit_section, ai_fill_needs_review, ai_fix_section_problems, analyze_extraction_quality,
    classify_document_with_ai, compute_draft_coverage, convert_chapters_to_sections,
    evaluate_unit_spiral, extract_chapter_knowledge_with_preset,
    extract_chapters_concurrent_with_progress, format_hygiene_line, load_last_project_id,
    load_source_text, probe_section_hygiene, profile_document, reextract_chapter_by_quality,
    reextract_knowledge_targeted, regenerate_lesson_in_section, regenerate_unit_in_section,
    run_generation_pipeline_resumable, save_last_project_id, score_section_quality,
    split_chapters_auto, validate_section_with_native, AiClient, AiConfig, Chapter, ChatMessage,
    ContentPart, DocumentKind, DocumentProfile, DraftCoverageReport, DraftGenerationRequest,
    ExtractionContext, ExtractionQualitySummary, GenerationMode, GenerationSummary, KnowledgeItem,
    KnowledgePromptTemplates, ModelRole, PipelineResumeState, PipelineStep, PoolKindCounts,
    PromptLibrary, QualityReport, SectionHygieneReport, StepStatus, TextbookPreset,
    TextbookProject, UnitSpiralReport, WorkshopStage,
};
use turna_course_core::{
    apply_bulk_import, apply_lessons_into_unit, apply_section_merge, apply_units_into_section,
    build_section_merge_plan, diff_sections, merge_section_resources_into_bundle,
    parse_section_draft, plan_bulk_import, preview_section_merge, validate_section_for_merge,
    BulkImportPlan, CourseStore, ImportStrategy, MergeItemAction, MergePreviewSummary, Problem,
    ProblemLevel, Section, SectionMergePlan,
};

const MAX_ATTACHMENTS: usize = 50;
const MAX_ATTACHMENT_TEXT_CHARS: usize = 12_000;
const ATTACHMENT_IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp"];
const ATTACHMENT_DOC_EXTS: &[&str] = &["pdf", "doc", "docx", "md", "txt", "csv", "json"];

use crate::dialogs::diff_view::{show_diff_view_dialog, DiffDialogOutcome, DiffViewState};
use crate::icons::Icon;
use crate::settings::AppSettings;
use crate::theme::{palette, BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::ui_kit::{
    accent_card, accent_subtle_button, clamped_field_width, clamped_width, flexible_scroll_height,
    icon_only_button, inset_panel, pane_header, primary_button, readable_tint_fg,
    responsive_action_row, responsive_two_col, responsive_window, secondary_button, soft_badge,
    stat_pill, step_indicator, surface_card,
};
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

pub enum SourceLoadTarget {
    ReplaceActive { project_id: Option<String> },
    NewProject { lang: String },
}

pub struct LoadedTextbook {
    pub path: PathBuf,
    pub profile: DocumentProfile,
    pub chapters: Vec<Chapter>,
}

fn build_workshop_attachment(path: &std::path::Path) -> Result<WorkshopAttachment, String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_string();
    if ATTACHMENT_IMAGE_EXTS.contains(&ext.as_str()) {
        let bytes = std::fs::read(path).map_err(|e| format!("读取图片失败: {e}"))?;
        let mime = match ext.as_str() {
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            "bmp" => "image/bmp",
            _ => "image/png",
        };
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        Ok(WorkshopAttachment {
            name,
            is_image: true,
            data_url_or_text: format!("data:{mime};base64,{b64}"),
            source_path: Some(path.to_path_buf()),
        })
    } else {
        let txt = load_source_text(path).map_err(|e| e.to_string())?;
        let excerpt: String = txt.chars().take(MAX_ATTACHMENT_TEXT_CHARS).collect();
        Ok(WorkshopAttachment {
            name,
            is_image: false,
            data_url_or_text: excerpt,
            source_path: Some(path.to_path_buf()),
        })
    }
}

fn spawn_attachment_load(tx: mpsc::Sender<WorkshopEvent>, path: PathBuf) {
    std::thread::spawn(move || {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            build_workshop_attachment(&path)
        }))
        .unwrap_or_else(|_| Err("读取附件后台任务发生内部错误".to_string()));
        match res {
            Ok(attachment) => {
                let _ = tx.send(WorkshopEvent::AttachmentLoaded { attachment });
            }
            Err(err) => {
                let _ = tx.send(WorkshopEvent::AttachmentLoadFailed(err));
            }
        }
    });
}

fn spawn_textbook_load(tx: mpsc::Sender<WorkshopEvent>, path: PathBuf, target: SourceLoadTarget) {
    std::thread::spawn(move || {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let text = load_source_text(&path).map_err(|e| e.to_string())?;
            let profile = profile_document(&text);
            let chapters = split_chapters_auto(&text);
            Ok(LoadedTextbook {
                path: path.clone(),
                profile,
                chapters,
            })
        }))
        .unwrap_or_else(|_| Err("读取教材后台任务发生内部错误".to_string()));
        let _ = tx.send(WorkshopEvent::TextbookLoaded {
            target,
            result: res,
        });
    });
}

pub enum WorkshopEvent {
    DocumentClassified(DocumentProfile),
    TextbookLoaded {
        target: SourceLoadTarget,
        result: Result<LoadedTextbook, String>,
    },
    AttachmentLoaded {
        attachment: WorkshopAttachment,
    },
    AttachmentLoadFailed(String),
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
    ChatDelta(String),
    ChatDone,
    Error(String),
}

fn direct_pool_counts(knowledge: &[KnowledgeItem]) -> PoolKindCounts {
    let mut vocab = 0usize;
    let mut expressions = 0usize;
    let mut grammar = 0usize;
    for k in knowledge {
        if !k.selected {
            continue;
        }
        match k.kind.as_str() {
            "vocab" => vocab += 1,
            "expression" => expressions += 1,
            "grammar" => grammar += 1,
            _ => {}
        }
    }
    let vocab = vocab.min(120);
    let expressions = expressions.min(60);
    let grammar = grammar.min(40);
    PoolKindCounts {
        vocab,
        expressions,
        grammar,
        total: vocab + expressions + grammar,
    }
}

fn knowledge_item_haystack(k: &KnowledgeItem) -> String {
    let mut s = String::with_capacity(k.term.len() + k.translation.len() + k.notes.len() + 4);
    s.push_str(&k.term);
    s.push('\n');
    s.push_str(&k.translation);
    s.push('\n');
    s.push_str(&k.notes);
    s.to_lowercase()
}

fn throttled_workshop_spinner(ui: &mut Ui, color: Color32) {
    const FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];
    let t = ui.ctx().input(|i| i.time);
    let idx = ((t * 8.0) as usize) % FRAMES.len();
    ui.colored_label(color, FRAMES[idx]);
    ui.ctx().request_repaint_after(Duration::from_millis(120));
}

#[derive(Default)]
struct Stage1Cache {
    valid: bool,
    project_id: String,
    chapters_rev: u64,
    knowledge_rev: u64,
    chapters_len: usize,
    knowledge_len: usize,
    char_counts: Vec<usize>,
    knowledge_counts_by_chapter: HashMap<usize, usize>,
}

#[derive(Default)]
struct Stage2Cache {
    eq_valid: bool,
    eq_project_id: String,
    eq_knowledge_rev: u64,
    eq_chapters_rev: u64,
    eq_knowledge_len: usize,
    eq_store_loaded: bool,
    eq_resources_rev: u64,
    extraction_quality: Option<ExtractionQualitySummary>,
    pool_counts: PoolKindCounts,
    haystacks_valid: bool,
    haystacks_project_id: String,
    haystacks_rev: u64,
    haystacks_len: usize,
    haystacks: Vec<String>,
    filter_valid: bool,
    filter_project_id: String,
    filter_rev: u64,
    filter_len: usize,
    filter_search: String,
    filter_kind: String,
    filter_chapter: Option<usize>,
    filtered_indices: Vec<usize>,
}

struct CachedBulkPreview {
    project_id: String,
    chapters_rev: u64,
    knowledge_rev: u64,
    store_rev: u64,
    strategy: ImportStrategy,
    level: String,
    template: String,
    sections: Vec<Section>,
    plan: BulkImportPlan,
}

struct CachedMergeAnalysis {
    store_rev: u64,
    strategy: ImportStrategy,
    target_mode: ImportTargetMode,
    preview: MergePreviewSummary,
    merge_errs: Vec<String>,
    detailed_plan: SectionMergePlan,
}

#[derive(Default)]
struct Stage4Cache {
    draft_valid: bool,
    project_id: String,
    draft_rev: u64,
    knowledge_rev: u64,
    has_draft: bool,
    parsed_section: Option<Result<Section, String>>,
    hygiene: Option<SectionHygieneReport>,
    hygiene_line: String,
    quality: Option<QualityReport>,
    coverage: Option<DraftCoverageReport>,
    lesson_item_counts: Vec<Vec<usize>>,
    // Lazily computed only when 6-dim drilldown CollapsingHeader is expanded
    spiral: Option<UnitSpiralReport>,
    // Cached merge preview/validation/plan for ImportTargetMode::Section
    merge_analysis: Option<CachedMergeAnalysis>,
    // Lazily computed only when show_bulk_preview is open
    bulk_preview: Option<CachedBulkPreview>,
}

#[derive(Default)]
struct FooterStatsCache {
    last_refresh: Option<Instant>,
    last_spend_bits: u64,
    today_tokens: u64,
    today_cny: f64,
    today_usd: f64,
    cache_hits: u64,
    cache_total: u64,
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

    // Lazy startup + per-stage caches & virtualization state
    projects_loaded: bool,
    chapters_rev: u64,
    knowledge_rev: u64,
    draft_rev: u64,
    stage1_cache: Stage1Cache,
    stage2_cache: Stage2Cache,
    stage4_cache: Stage4Cache,
    chat_heights_inline: Vec<f32>,
    chat_width_bucket_inline: i32,
    chat_heights_modal: Vec<f32>,
    chat_width_bucket_modal: i32,
    footer_stats: FooterStatsCache,
}

impl WorkshopState {
    pub fn new(projects_root: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        let prompt_lib_path = projects_root
            .parent()
            .unwrap_or(&projects_root)
            .join("prompt_library.json");
        Self {
            projects_root,
            projects: Vec::new(),
            active_project: None,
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
            prompt_library: PromptLibrary::default(),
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
            projects_loaded: false,
            chapters_rev: 1,
            knowledge_rev: 1,
            draft_rev: 1,
            stage1_cache: Stage1Cache::default(),
            stage2_cache: Stage2Cache::default(),
            stage4_cache: Stage4Cache::default(),
            chat_heights_inline: Vec::new(),
            chat_width_bucket_inline: 0,
            chat_heights_modal: Vec::new(),
            chat_width_bucket_modal: 0,
            footer_stats: FooterStatsCache::default(),
        }
    }

    pub fn ensure_loaded(&mut self) {
        if self.projects_loaded {
            return;
        }
        self.projects_loaded = true;
        self.projects = TextbookProject::load_all(&self.projects_root);
        if self.active_project.is_none() {
            self.active_project = load_last_project_id(&self.projects_root)
                .and_then(|last_id| self.projects.iter().find(|p| p.id == last_id).cloned());
        }
        self.prompt_library = PromptLibrary::load(&self.prompt_lib_path);
        self.bump_all_revs();
    }

    fn bump_chapters_rev(&mut self) {
        self.chapters_rev = self.chapters_rev.wrapping_add(1);
    }

    fn bump_knowledge_rev(&mut self) {
        self.knowledge_rev = self.knowledge_rev.wrapping_add(1);
    }

    fn bump_draft_rev(&mut self) {
        self.draft_rev = self.draft_rev.wrapping_add(1);
    }

    fn bump_all_revs(&mut self) {
        self.bump_chapters_rev();
        self.bump_knowledge_rev();
        self.bump_draft_rev();
    }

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
                && !proj
                    .chapters
                    .iter()
                    .any(|c| c.idx == self.selected_chapter_idx)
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
                        format!(
                            "AI 分类结果：{}（{:.0}%）— {}",
                            prof.kind.label(),
                            prof.confidence * 100.0,
                            prof.reason
                        ),
                        false,
                    ));
                }
                WorkshopEvent::TextbookLoaded { target, result } => match result {
                    Ok(loaded) => {
                        let chapter_count = loaded.chapters.len();
                        match target {
                            SourceLoadTarget::ReplaceActive { project_id } => {
                                if let Some(proj) = &mut self.active_project {
                                    if project_id.as_ref().is_some_and(|expected| {
                                        proj.id.as_str() != expected.as_str()
                                    }) {
                                        self.status_notice = Some((
                                            "活动项目已切换，已忽略过期的教材读取结果".to_string(),
                                            true,
                                        ));
                                    } else {
                                        self.textbook_preset =
                                            TextbookPreset::from_document_kind(loaded.profile.kind);
                                        proj.profile = Some(loaded.profile);
                                        proj.chapters = loaded.chapters;
                                        proj.source_file = Some(loaded.path.display().to_string());
                                        proj.is_blank = false;
                                        self.chapter_keep =
                                            proj.chapters.iter().map(|c| c.idx).collect();
                                        let _ = proj.save_to_dir(&self.projects_root);
                                        self.chapters_rev = self.chapters_rev.wrapping_add(1);
                                        self.status_notice = Some((
                                            format!("已载入教材：共切分 {chapter_count} 章"),
                                            false,
                                        ));
                                    }
                                } else {
                                    self.status_notice =
                                        Some(("当前没有活动项目，无法替换教材".to_string(), true));
                                }
                            }
                            SourceLoadTarget::NewProject { lang } => {
                                let mut proj = TextbookProject::new_blank(
                                    loaded
                                        .path
                                        .file_stem()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("教材项目"),
                                    lang,
                                );
                                proj.is_blank = false;
                                proj.stage = WorkshopStage::Materials;
                                proj.source_file = Some(loaded.path.display().to_string());
                                proj.profile = Some(loaded.profile);
                                proj.chapters = loaded.chapters;
                                let _ = proj.save_to_dir(&self.projects_root);
                                save_last_project_id(&self.projects_root, &proj.id);
                                self.active_project = Some(proj);
                                self.projects = TextbookProject::load_all(&self.projects_root);
                                self.bump_all_revs();
                                self.status_notice = Some((
                                    format!("已从教材新建项目：共切分 {chapter_count} 章"),
                                    false,
                                ));
                            }
                        }
                    }
                    Err(e) => {
                        self.status_notice = Some((format!("读取教材失败: {e}"), true));
                    }
                },
                WorkshopEvent::AttachmentLoaded { attachment } => {
                    if self.attachments.len() >= MAX_ATTACHMENTS {
                        self.status_notice =
                            Some((format!("附件已达上限 {MAX_ATTACHMENTS} 个"), true));
                    } else {
                        let name = attachment.name.clone();
                        let is_image = attachment.is_image;
                        self.attachments.push(attachment);
                        if is_image {
                            self.status_notice = Some((format!("已添加图片附件：{name}"), false));
                        }
                    }
                }
                WorkshopEvent::AttachmentLoadFailed(err) => {
                    self.status_notice = Some((format!("读取附件失败: {err}"), true));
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
                    self.bump_knowledge_rev();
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
                    self.bump_knowledge_rev();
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
                    if added > 0 {
                        self.bump_knowledge_rev();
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
                    self.bump_knowledge_rev();
                    self.busy_label =
                        format!("批量抽取中 [{done}/{total}] · 预计剩余 ~{eta_secs}s");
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
                    self.bump_draft_rev();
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
    state.ensure_loaded();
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
        ctx.request_repaint_after(std::time::Duration::from_millis(120));
    }

    // Handle drag-and-drop files onto the Workshop window
    let dropped: Vec<PathBuf> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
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
                state.status_notice = Some((format!("附件已达上限 {MAX_ATTACHMENTS} 个"), true));
                continue;
            }
            spawn_attachment_load(state.tx.clone(), path);
        } else if ATTACHMENT_DOC_EXTS.contains(&ext.as_str()) {
            if let Some(project_id) = state.active_project.as_ref().map(|p| p.id.clone()) {
                spawn_textbook_load(
                    state.tx.clone(),
                    path,
                    SourceLoadTarget::ReplaceActive {
                        project_id: Some(project_id),
                    },
                );
            }
        }
    }

    if state.active_project.is_none() {
        show_project_library(ui, state);
        return WorkshopAction::None;
    }

    let p = palette(ui.ctx());
    let mut action = WorkshopAction::None;
    let mut back_to_library = false;

    if let Some(proj) = &mut state.active_project {
        let stage_idx = match proj.stage {
            WorkshopStage::Materials => 0,
            WorkshopStage::Knowledge => 1,
            WorkshopStage::Draft => 2,
            WorkshopStage::Import => 3,
        };
        pane_header(
            ui,
            p.domain_workshop,
            Icon::Sparkles,
            &proj.name,
            Some("AI 课程工坊 · 四阶段创作画布"),
            |ui| {
                if state.busy {
                    if accent_subtle_button(ui, Some(Icon::X), "取消任务", p.danger).clicked() {
                        state.cancel_flag.store(true, Ordering::Relaxed);
                    }
                    throttled_workshop_spinner(ui, p.domain_workshop);
                    ui.label(&state.busy_label);
                }
                if secondary_button(ui, Some(Icon::FolderOpen), "← 项目库").clicked() {
                    back_to_library = true;
                }
            },
        );
        ui.add_space(6.0);
        if let Some(clicked_stage) = step_indicator(
            ui,
            stage_idx,
            &[
                ("素材切章", "文档切分"),
                ("知识池", "词汇与语法"),
                ("AI 草稿", "流水线生成"),
                ("导入审阅", "校验与合并"),
            ],
            p.domain_workshop,
        ) {
            proj.stage = match clicked_stage {
                0 => WorkshopStage::Materials,
                1 => WorkshopStage::Knowledge,
                2 => WorkshopStage::Draft,
                _ => WorkshopStage::Import,
            };
            let _ = proj.save_to_dir(&state.projects_root);
        }
    }
    if back_to_library {
        if let Some(proj) = state.active_project.take() {
            let _ = proj.save_to_dir(&state.projects_root);
            state.projects = TextbookProject::load_all(&state.projects_root);
        }
        state.chapter_keep.clear();
        state.focus_item_ids.clear();
        return WorkshopAction::None;
    }

    if let Some((msg, is_err)) = &state.status_notice {
        ui.add_space(4.0);
        ui.colored_label(if *is_err { DANGER_RED } else { SUCCESS_GREEN }, msg);
    }
    ui.add_space(6.0);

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

    // Footer bar: model / cache / token usage (USD + CNY) — lock-free fast spend check + 500ms throttled stats refresh
    ui.add_space(6.0);
    let fast_spend_bits = ai_client.usage.today_spend_usd_fast().to_bits();
    let need_footer_refresh = state.footer_stats.last_refresh.is_none_or(|t| {
        t.elapsed() >= Duration::from_millis(500)
            || state.footer_stats.last_spend_bits != fast_spend_bits
    });
    if need_footer_refresh {
        let sum = ai_client.usage.summary();
        let cache = ai_client.cache.stats();
        state.footer_stats = FooterStatsCache {
            last_refresh: Some(Instant::now()),
            last_spend_bits: fast_spend_bits,
            today_tokens: sum.today.total_tokens,
            today_cny: sum.today.estimated_cost_cny,
            today_usd: sum.today.estimated_cost_usd,
            cache_hits: cache.hits,
            cache_total: cache.hits + cache.misses,
        };
    }
    let fs = &state.footer_stats;
    inset_panel(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            stat_pill(
                ui,
                p.domain_workshop,
                "JSON",
                ai_cfg.model_for(ModelRole::Json),
            );
            stat_pill(
                ui,
                p.domain_copilot,
                "Chat",
                ai_cfg.model_for(ModelRole::Chat),
            );
            stat_pill(
                ui,
                p.domain_overview,
                "缓存",
                &format!("{}/{}", fs.cache_hits, fs.cache_total),
            );
            stat_pill(
                ui,
                p.domain_resources,
                "今日",
                &format!(
                    "{} tok · ¥{:.3} / ${:.4}",
                    fs.today_tokens, fs.today_cny, fs.today_usd
                ),
            );
        });
    });

    action
}

fn show_project_library(ui: &mut Ui, state: &mut WorkshopState) {
    let p = palette(ui.ctx());
    let sub = format!(
        "存储目录：{} · 双轨道创作（教材切章抽取 / 空白 AI 对话创作）",
        state.projects_root.display()
    );
    pane_header(
        ui,
        p.domain_workshop,
        Icon::Sparkles,
        "AI 课程工坊 · 项目库",
        Some(&sub),
        |_| {},
    );
    ui.add_space(8.0);

    surface_card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("项目名:");
            ui.add(TextEdit::singleline(&mut state.new_project_name).desired_width(200.0));
            ui.label("目标语言:");
            ui.add(TextEdit::singleline(&mut state.new_project_lang).desired_width(60.0));
            if primary_button(ui, Some(Icon::Sparkles), "新建空白 AI 项目").clicked() {
                let proj = TextbookProject::new_blank(
                    state.new_project_name.clone(),
                    state.new_project_lang.clone(),
                );
                let _ = proj.save_to_dir(&state.projects_root);
                save_last_project_id(&state.projects_root, &proj.id);
                state.active_project = Some(proj);
                state.projects = TextbookProject::load_all(&state.projects_root);
                state.bump_all_revs();
            }
            if accent_subtle_button(
                ui,
                Some(Icon::BookOpen),
                "从教材新建 (.md/.txt/.docx/.pdf)...",
                p.domain_workshop,
            )
            .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("教材文档", &["md", "txt", "docx", "pdf"])
                    .pick_file()
                {
                    let lang = state.new_project_lang.clone();
                    state.status_notice =
                        Some(("正在后台读取教材并切分章节...".to_string(), false));
                    spawn_textbook_load(
                        state.tx.clone(),
                        path,
                        SourceLoadTarget::NewProject { lang },
                    );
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
            for (i, proj) in state.projects.iter().enumerate() {
                let badge = if proj.is_blank { "空白 AI" } else { "教材" };
                let proj_acc = if proj.is_blank {
                    p.domain_workshop
                } else {
                    p.domain_overview
                };
                accent_card(ui, proj_acc, |ui| {
                    responsive_action_row(
                        ui,
                        420.0,
                        |ui| {
                            soft_badge(ui, badge, proj_acc);
                            ui.strong(&proj.name);
                            soft_badge(ui, &proj.target_lang.to_uppercase(), p.accent_text);
                            ui.label(
                                RichText::new(format!(
                                    "{} 章 · {} 知识点{}",
                                    proj.chapters.len(),
                                    proj.knowledge.len(),
                                    if proj.draft_section_json.is_some() {
                                        " · 有草稿"
                                    } else {
                                        ""
                                    }
                                ))
                                .small()
                                .color(p.text_muted),
                            );
                        },
                        |ui| {
                            if icon_only_button(ui, Icon::Trash, 14.0, false)
                                .on_hover_text("删除此工坊项目")
                                .clicked()
                            {
                                delete_id = Some(proj.id.clone());
                            }
                            if secondary_button(ui, Some(Icon::ExternalLink), "打开").clicked() {
                                open_idx = Some(i);
                            }
                        },
                    );
                });
                ui.add_space(4.0);
            }
            if let Some(idx) = open_idx {
                let p = state.projects[idx].clone();
                save_last_project_id(&state.projects_root, &p.id);
                state.active_project = Some(p);
                state.bump_all_revs();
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

    let (trigger_batch_all, trigger_ai_classify) = show_materials_toolbar(
        ui,
        &proj.id,
        &proj.chapters,
        &proj.profile,
        &mut state.textbook_preset,
        &mut state.extract_concurrency,
        &mut state.chapter_keep,
        &mut state.status_notice,
        &state.tx,
        state.busy,
    );
    ui.weak("支持直接拖入 .md/.txt/.docx/.pdf 教材文件或 .png/.jpg 图片附件。");
    ui.separator();

    // Update Stage 1 chapter char counts & knowledge counts cache only when chapters/knowledge change
    update_stage1_cache(
        &proj.id,
        &proj.chapters,
        &proj.knowledge,
        state.chapters_rev,
        state.knowledge_rev,
        &mut state.stage1_cache,
    );

    let trigger_extract = show_materials_chapter_list(
        ui,
        &proj.chapters,
        &state.stage1_cache,
        &mut state.chapter_keep,
        &mut state.preview_chapter_idx,
        state.busy,
    );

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
        let resolved_prompt = KnowledgePromptTemplates::resolve_from_settings_map(
            &settings.extraction_prompts,
            &proj.target_lang,
            &proj.source_lang,
            doc_kind,
        );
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
            let (rtx, rrx) = mpsc::channel::<(usize, Result<(Vec<KnowledgeItem>, bool), String>)>();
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
            let resolved_prompt = KnowledgePromptTemplates::resolve_from_settings_map(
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
fn show_materials_toolbar(
    ui: &mut Ui,
    project_id: &str,
    chapters: &[Chapter],
    profile: &Option<DocumentProfile>,
    textbook_preset: &mut TextbookPreset,
    extract_concurrency: &mut usize,
    chapter_keep: &mut BTreeSet<usize>,
    status_notice: &mut Option<(String, bool)>,
    tx: &mpsc::Sender<WorkshopEvent>,
    busy: bool,
) -> (bool, bool) {
    let mut trigger_batch_all = false;
    let mut trigger_ai_classify = false;
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("📂 载入/替换教材 (.md / .txt / .docx / .pdf)")
            .clicked()
        {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("教材文档", &["md", "txt", "docx", "pdf"])
                .pick_file()
            {
                *status_notice = Some(("正在后台读取教材并切分章节...".to_string(), false));
                let project_id = Some(project_id.to_string());
                spawn_textbook_load(
                    tx.clone(),
                    path,
                    SourceLoadTarget::ReplaceActive { project_id },
                );
            }
        }
        ui.label("抽取预设:");
        let preset_spec = textbook_preset.spec();
        ComboBox::from_id_salt("ws_textbook_preset")
            .selected_text(preset_spec.label)
            .width(100.0)
            .show_ui(ui, |ui| {
                for &pr in TextbookPreset::ALL {
                    let sp = pr.spec();
                    ui.selectable_value(textbook_preset, pr, sp.label)
                        .on_hover_text(sp.description);
                }
            });
        ui.label("并发:");
        ui.add(egui::DragValue::new(extract_concurrency).range(1..=3));

        if !chapters.is_empty() {
            if ui.small_button("全选").clicked() {
                *chapter_keep = chapters.iter().map(|c| c.idx).collect();
            }
            if ui.small_button("反选").clicked() {
                let all: BTreeSet<usize> = chapters.iter().map(|c| c.idx).collect();
                let inverted: BTreeSet<usize> = all.difference(&*chapter_keep).copied().collect();
                *chapter_keep = inverted;
            }
            let keep_cnt = chapters
                .iter()
                .filter(|c| chapter_keep.contains(&c.idx))
                .count();
            if ui
                .add_enabled(
                    !busy && keep_cnt > 0,
                    egui::Button::new(format!("⚡ 并发抽取已选 {keep_cnt} 章")),
                )
                .clicked()
            {
                trigger_batch_all = true;
            }
            if ui
                .add_enabled(!busy, egui::Button::new("🤖 AI 识别体裁"))
                .clicked()
            {
                trigger_ai_classify = true;
            }
        }
        if let Some(prof) = profile {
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
    (trigger_batch_all, trigger_ai_classify)
}

fn update_stage1_cache(
    project_id: &str,
    chapters: &[Chapter],
    knowledge: &[KnowledgeItem],
    chapters_rev: u64,
    knowledge_rev: u64,
    s1: &mut Stage1Cache,
) {
    let s1_hit = s1.valid
        && s1.project_id.as_str() == project_id
        && s1.chapters_rev == chapters_rev
        && s1.knowledge_rev == knowledge_rev
        && s1.chapters_len == chapters.len()
        && s1.knowledge_len == knowledge.len();
    if !s1_hit {
        s1.char_counts = chapters
            .iter()
            .map(|c| c.markdown.chars().count())
            .collect();
        s1.knowledge_counts_by_chapter.clear();
        for k in knowledge {
            *s1.knowledge_counts_by_chapter
                .entry(k.chapter_idx)
                .or_insert(0) += 1;
        }
        s1.project_id.clear();
        s1.project_id.push_str(project_id);
        s1.chapters_rev = chapters_rev;
        s1.knowledge_rev = knowledge_rev;
        s1.chapters_len = chapters.len();
        s1.knowledge_len = knowledge.len();
        s1.valid = true;
    }
}

fn show_materials_chapter_list(
    ui: &mut Ui,
    chapters: &[Chapter],
    cache: &Stage1Cache,
    chapter_keep: &mut BTreeSet<usize>,
    preview_chapter_idx: &mut Option<usize>,
    busy: bool,
) -> Option<usize> {
    let mut trigger_extract: Option<usize> = None;
    ScrollArea::vertical().show(ui, |ui| {
        if chapters.is_empty() {
            ui.weak("尚未载入教材章节（空白项目可直接跳至「③ 草稿」阶段，或直接拖入文档）。");
        } else {
            for (ch_i, ch) in chapters.iter().enumerate() {
                let extracted_cnt = cache
                    .knowledge_counts_by_chapter
                    .get(&ch.idx)
                    .copied()
                    .unwrap_or(0);
                let char_cnt = cache.char_counts.get(ch_i).copied().unwrap_or(0);
                let mut keep = chapter_keep.contains(&ch.idx);
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut keep, "").changed() {
                            if keep {
                                chapter_keep.insert(ch.idx);
                            } else {
                                chapter_keep.remove(&ch.idx);
                            }
                        }
                        ui.colored_label(BRAND_TEAL, format!("Ch.{}", ch.idx));
                        ui.strong(&ch.title);
                        ui.weak(format!("({char_cnt} 字符 · 已抽 {extracted_cnt} 条)"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled(!busy, egui::Button::new("🤖 AI 抽取本章"))
                                .clicked()
                            {
                                trigger_extract = Some(ch.idx);
                            }
                            if ui.small_button("👁 预览原文").clicked() {
                                *preview_chapter_idx = Some(ch.idx);
                            }
                        });
                    });
                });
                ui.add_space(4.0);
            }
        }
    });
    trigger_extract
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

    // Update Stage 2 extraction quality + direct pool counts cache (NO grounded_pool_json()!)
    update_stage2_extraction_cache(
        &*proj,
        store,
        state.knowledge_rev,
        state.chapters_rev,
        &mut state.stage2_cache,
    );
    let s2 = &mut state.stage2_cache;
    let pool_counts = s2.pool_counts;
    let Some(eq) = s2.extraction_quality.as_ref() else {
        return;
    };

    let mut knowledge_mutated =
        show_knowledge_summary_bar(ui, proj, eq, pool_counts, &state.projects_root);

    // Per-chapter extraction quality scores & diagnostics
    show_knowledge_quality_diagnostics(ui, eq);

    let (targeted_reextract, trigger_quality_reextract) = show_knowledge_chapter_controls(
        ui,
        &proj.chapters,
        eq,
        &mut state.selected_chapter_idx,
        state.busy,
    );

    // Filter & batch bar
    if show_knowledge_filter_bar(
        ui,
        proj,
        &mut state.knowledge_search,
        &mut state.knowledge_kind_filter,
        &mut state.knowledge_chapter_filter,
        &state.projects_root,
    ) {
        knowledge_mutated = true;
    }

    // Update pre-lowercased haystacks & filtered indices cache (zero String allocs on cache hit)
    update_knowledge_haystacks_cache(
        &proj.id,
        &proj.knowledge,
        state.knowledge_rev,
        &mut s2.haystacks_valid,
        &mut s2.haystacks_project_id,
        &mut s2.haystacks_rev,
        &mut s2.haystacks_len,
        &mut s2.haystacks,
    );
    update_knowledge_filter_cache(
        &proj.id,
        &proj.knowledge,
        state.knowledge_rev,
        &state.knowledge_search,
        &state.knowledge_kind_filter,
        state.knowledge_chapter_filter,
        &mut s2.filter_valid,
        &mut s2.filter_project_id,
        &mut s2.filter_rev,
        &mut s2.filter_len,
        &mut s2.filter_search,
        &mut s2.filter_kind,
        &mut s2.filter_chapter,
        &s2.haystacks,
        &mut s2.filtered_indices,
    );

    let p_k = palette(ui.ctx());
    let mut edited_idx: Option<usize> = None;
    let mut rm_idx: Option<usize> = None;
    responsive_two_col(ui, 680.0, |ui, col| {
        if col == 0 {
            let (edited, removed) =
                show_knowledge_rows_column(ui, &mut proj.knowledge, &s2.filtered_indices, p_k);
            if edited.is_some() {
                edited_idx = edited;
            }
            if removed.is_some() {
                rm_idx = removed;
            }
        } else {
            show_knowledge_bubble_pool(
                ui,
                &proj.knowledge,
                &mut state.focus_item_ids,
                pool_counts,
                p_k,
            );
        }
    });

    if let Some(i) = rm_idx {
        proj.knowledge.remove(i);
        knowledge_mutated = true;
    } else if let Some(i) = edited_idx {
        if let (Some(slot), Some(item)) = (s2.haystacks.get_mut(i), proj.knowledge.get(i)) {
            *slot = knowledge_item_haystack(item);
        }
        knowledge_mutated = true;
    }
    if knowledge_mutated {
        state.knowledge_rev = state.knowledge_rev.wrapping_add(1);
        if edited_idx.is_some() && rm_idx.is_none() {
            s2.haystacks_rev = state.knowledge_rev;
        }
    }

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

fn update_stage2_extraction_cache(
    proj: &TextbookProject,
    store: &CourseStore,
    knowledge_rev: u64,
    chapters_rev: u64,
    s2: &mut Stage2Cache,
) {
    let store_loaded = store.is_loaded();
    let res_rev = store.resources_revision();
    let eq_hit = s2.eq_valid
        && s2.eq_project_id == proj.id
        && s2.eq_knowledge_rev == knowledge_rev
        && s2.eq_chapters_rev == chapters_rev
        && s2.eq_knowledge_len == proj.knowledge.len()
        && s2.eq_store_loaded == store_loaded
        && s2.eq_resources_rev == res_rev;
    if !eq_hit {
        s2.extraction_quality = Some(analyze_extraction_quality(
            proj,
            store_loaded.then_some(&store.bundle),
        ));
        s2.pool_counts = direct_pool_counts(&proj.knowledge);
        s2.eq_project_id.clear();
        s2.eq_project_id.push_str(&proj.id);
        s2.eq_knowledge_rev = knowledge_rev;
        s2.eq_chapters_rev = chapters_rev;
        s2.eq_knowledge_len = proj.knowledge.len();
        s2.eq_store_loaded = store_loaded;
        s2.eq_resources_rev = res_rev;
        s2.eq_valid = true;
    }
}

fn show_knowledge_summary_bar(
    ui: &mut Ui,
    proj: &mut TextbookProject,
    eq: &ExtractionQualitySummary,
    pool_counts: PoolKindCounts,
    projects_root: &std::path::Path,
) -> bool {
    let mut knowledge_mutated = false;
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
            knowledge_mutated = true;
        }
        if ui.small_button("清空勾选").clicked() {
            for k in &mut proj.knowledge {
                k.selected = false;
            }
            knowledge_mutated = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("带着勾选池去生成草稿 →").clicked() {
                proj.stage = WorkshopStage::Draft;
                let _ = proj.save_to_dir(projects_root);
            }
        });
    });
    knowledge_mutated
}

fn show_knowledge_quality_diagnostics(ui: &mut Ui, eq: &ExtractionQualitySummary) {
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
}

fn show_knowledge_chapter_controls(
    ui: &mut Ui,
    chapters: &[Chapter],
    eq: &ExtractionQualitySummary,
    selected_chapter_idx: &mut usize,
    busy: bool,
) -> (Option<&'static str>, Option<(usize, Vec<String>)>) {
    let mut targeted_reextract: Option<&'static str> = None;
    let mut trigger_quality_reextract: Option<(usize, Vec<String>)> = None;
    if !chapters.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.label("操作章节:");
            let cur_title = chapters
                .iter()
                .find(|c| c.idx == *selected_chapter_idx)
                .map(|c| format!("Ch.{} {}", c.idx, c.title))
                .unwrap_or_else(|| format!("Ch.{}", *selected_chapter_idx));
            ComboBox::from_id_salt("ws_kn_ch_sel")
                .selected_text(cur_title)
                .width(180.0)
                .show_ui(ui, |ui| {
                    for ch in chapters {
                        ui.selectable_value(
                            selected_chapter_idx,
                            ch.idx,
                            format!("Ch.{} {}", ch.idx, ch.title),
                        );
                    }
                });
            if let Some(cs) = eq
                .chapter_scores
                .iter()
                .find(|s| s.chapter_idx == *selected_chapter_idx)
            {
                let mean =
                    (cs.coverage + cs.duplicate_rate + cs.consistency + cs.cjk_leakage) / 4.0;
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
                    .add_enabled(!busy, egui::Button::new("🔧 AI 质量回灌重抽本章"))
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
                if ui.add_enabled(!busy, egui::Button::new(label)).clicked() {
                    targeted_reextract = Some(kind);
                }
            }
        });
    }
    (targeted_reextract, trigger_quality_reextract)
}

fn show_knowledge_filter_bar(
    ui: &mut Ui,
    proj: &mut TextbookProject,
    knowledge_search: &mut String,
    knowledge_kind_filter: &mut String,
    knowledge_chapter_filter: &mut Option<usize>,
    projects_root: &std::path::Path,
) -> bool {
    let mut knowledge_mutated = false;
    ui.horizontal_wrapped(|ui| {
        ui.label("🔍 搜索:");
        ui.add(
            TextEdit::singleline(knowledge_search)
                .hint_text("词条 / 释义 / 备注...")
                .desired_width(160.0),
        );
        for (k, lbl) in [
            ("all", "全部"),
            ("vocab", "词汇"),
            ("expression", "表达"),
            ("grammar", "语法"),
        ] {
            if ui
                .selectable_label(*knowledge_kind_filter == k, lbl)
                .clicked()
            {
                knowledge_kind_filter.clear();
                knowledge_kind_filter.push_str(k);
            }
        }
        ComboBox::from_id_salt("ws_kn_ch_filter")
            .selected_text(match *knowledge_chapter_filter {
                Some(i) => format!("仅 Ch.{i}"),
                None => "全部章节".to_string(),
            })
            .width(96.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(knowledge_chapter_filter, None, "全部章节");
                for ch in &proj.chapters {
                    ui.selectable_value(
                        knowledge_chapter_filter,
                        Some(ch.idx),
                        format!("Ch.{}", ch.idx),
                    );
                }
            });
        if ui.small_button("🗑 批量删除未勾选").clicked() {
            proj.knowledge.retain(|k| k.selected);
            let _ = proj.save_to_dir(projects_root);
            knowledge_mutated = true;
        }
    });
    ui.separator();
    knowledge_mutated
}

#[allow(clippy::too_many_arguments)]
fn update_knowledge_haystacks_cache(
    project_id: &str,
    knowledge: &[KnowledgeItem],
    knowledge_rev: u64,
    haystacks_valid: &mut bool,
    haystacks_project_id: &mut String,
    haystacks_rev: &mut u64,
    haystacks_len: &mut usize,
    haystacks: &mut Vec<String>,
) {
    let hay_hit = *haystacks_valid
        && haystacks_project_id.as_str() == project_id
        && *haystacks_rev == knowledge_rev
        && *haystacks_len == knowledge.len();
    if !hay_hit {
        *haystacks = knowledge.iter().map(knowledge_item_haystack).collect();
        haystacks_project_id.clear();
        haystacks_project_id.push_str(project_id);
        *haystacks_rev = knowledge_rev;
        *haystacks_len = knowledge.len();
        *haystacks_valid = true;
    }
}

#[allow(clippy::too_many_arguments)]
fn update_knowledge_filter_cache(
    project_id: &str,
    knowledge: &[KnowledgeItem],
    knowledge_rev: u64,
    knowledge_search: &str,
    knowledge_kind_filter: &str,
    knowledge_chapter_filter: Option<usize>,
    filter_valid: &mut bool,
    filter_project_id: &mut String,
    filter_rev: &mut u64,
    filter_len: &mut usize,
    filter_search: &mut String,
    filter_kind: &mut String,
    filter_chapter: &mut Option<usize>,
    haystacks: &[String],
    filtered_indices: &mut Vec<usize>,
) {
    let filt_hit = *filter_valid
        && filter_project_id.as_str() == project_id
        && *filter_rev == knowledge_rev
        && *filter_len == knowledge.len()
        && *filter_search == knowledge_search
        && *filter_kind == knowledge_kind_filter
        && *filter_chapter == knowledge_chapter_filter;
    if !filt_hit {
        let q_lower = knowledge_search.trim().to_lowercase();
        let kind_f = knowledge_kind_filter;
        let ch_f = knowledge_chapter_filter;
        filtered_indices.clear();
        for (i, item) in knowledge.iter().enumerate() {
            if kind_f != "all" && item.kind != kind_f {
                continue;
            }
            if let Some(cid) = ch_f {
                if item.chapter_idx != cid {
                    continue;
                }
            }
            if !q_lower.is_empty() && !haystacks[i].contains(&q_lower) {
                continue;
            }
            filtered_indices.push(i);
        }
        filter_project_id.clear();
        filter_project_id.push_str(project_id);
        *filter_rev = knowledge_rev;
        *filter_len = knowledge.len();
        filter_search.clear();
        filter_search.push_str(knowledge_search);
        filter_kind.clear();
        filter_kind.push_str(knowledge_kind_filter);
        *filter_chapter = knowledge_chapter_filter;
        *filter_valid = true;
    }
}

fn show_knowledge_rows_column(
    ui: &mut Ui,
    knowledge: &mut [KnowledgeItem],
    filtered_indices: &[usize],
    p_k: crate::theme::TurnaPalette,
) -> (Option<usize>, Option<usize>) {
    let mut edited_idx: Option<usize> = None;
    let mut rm_idx: Option<usize> = None;
    let total_rows = filtered_indices.len();
    let row_h = 26.0_f32;
    ScrollArea::vertical()
        .id_salt("knowledge_review_scroll")
        .max_height(flexible_scroll_height(ui, 30.0, 220.0))
        .show_rows(ui, row_h, total_rows, |ui, row_range| {
            let start = row_range.start.min(total_rows);
            let end = row_range.end.min(total_rows);
            for &i in filtered_indices
                .iter()
                .skip(start)
                .take(end.saturating_sub(start))
            {
                let Some(item) = knowledge.get_mut(i) else {
                    continue;
                };
                ui.push_id(i, |ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), row_h),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            let mut row_changed = false;
                            if ui.checkbox(&mut item.selected, "").changed() {
                                row_changed = true;
                            }
                            ui.label(
                                RichText::new(format!("C{}", item.chapter_idx))
                                    .small()
                                    .color(p_k.text_muted),
                            );
                            soft_badge(ui, &item.kind, p_k.domain_workshop);
                            if ui
                                .add(
                                    TextEdit::singleline(&mut item.term)
                                        .desired_width(clamped_width(ui, 105.0, 72.0)),
                                )
                                .changed()
                            {
                                row_changed = true;
                            }
                            if ui
                                .add(
                                    TextEdit::singleline(&mut item.translation)
                                        .desired_width(clamped_width(ui, 105.0, 72.0)),
                                )
                                .changed()
                            {
                                row_changed = true;
                            }
                            if ui
                                .add(
                                    TextEdit::singleline(&mut item.notes)
                                        .hint_text("发音/标签备注")
                                        .desired_width(clamped_width(ui, 88.0, 64.0)),
                                )
                                .changed()
                            {
                                row_changed = true;
                            }
                            if icon_only_button(ui, Icon::Trash, 13.0, false)
                                .on_hover_text("删除知识点")
                                .clicked()
                            {
                                rm_idx = Some(i);
                            }
                            if row_changed {
                                edited_idx = Some(i);
                            }
                        },
                    );
                });
            }
        });
    (edited_idx, rm_idx)
}

fn show_knowledge_bubble_pool(
    ui: &mut Ui,
    knowledge: &[KnowledgeItem],
    focus_item_ids: &mut BTreeSet<String>,
    pool_counts: PoolKindCounts,
    p_k: crate::theme::TurnaPalette,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!(
                "互动气泡池 (词 {} · 表达 {} · 语法 {} · 已聚焦 {})",
                pool_counts.vocab,
                pool_counts.expressions,
                pool_counts.grammar,
                focus_item_ids.len()
            ))
            .strong()
            .color(p_k.text),
        );
        if !focus_item_ids.is_empty() && ui.small_button("清空聚焦").clicked() {
            focus_item_ids.clear();
        }
    });
    ui.label(
        RichText::new("点击任意气泡可加入/移出「草稿」AI Orbit 重点聚焦子集。")
            .small()
            .color(p_k.text_muted),
    );
    ui.add_space(4.0);
    ScrollArea::vertical()
        .id_salt("knowledge_bubble_scroll")
        .max_height(flexible_scroll_height(ui, 60.0, 180.0))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for item in knowledge.iter().filter(|k| k.selected).take(200) {
                    let key = if item.id.is_empty() {
                        item.term.clone()
                    } else {
                        item.id.clone()
                    };
                    let focused = focus_item_ids.contains(&key);
                    let lbl = if focused {
                        format!("★ {} · {}", item.term, item.translation)
                    } else {
                        format!("{} · {}", item.term, item.translation)
                    };
                    let btn = egui::Button::new(RichText::new(lbl).small().color(if focused {
                        readable_tint_fg(p_k.domain_workshop, p_k.is_dark())
                    } else {
                        p_k.text_secondary
                    }))
                    .fill(if focused {
                        p_k.soft_chip_bg(p_k.domain_workshop)
                    } else {
                        p_k.bg_surface
                    })
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        if focused {
                            crate::theme::soft_tint(p_k.domain_workshop, 90)
                        } else {
                            p_k.border_subtle
                        },
                    ));
                    if ui.add(btn).clicked() {
                        if focused {
                            focus_item_ids.remove(&key);
                        } else {
                            focus_item_ids.insert(key);
                        }
                    }
                }
            });
        });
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
    let img_cnt = state.image_attachment_count();
    if state.active_project.is_none() {
        return WorkshopAction::None;
    }
    let mut action = WorkshopAction::None;
    let genre_label = state
        .active_project
        .as_ref()
        .and_then(|p| p.profile.as_ref())
        .map(|p| p.kind.label())
        .unwrap_or("教材");
    let pool_counts = direct_pool_counts(&state.active_project.as_ref().unwrap().knowledge);

    let ctrl_enter = !state.busy && ctx.input(|i| i.modifiers.command && i.key_pressed(Key::Enter));
    let (mut trigger_generate, mut use_resume) = (ctrl_enter, false);
    let (tg, ur) = draft_params_frame(ui, state, &pool_counts, genre_label);
    trigger_generate |= tg;
    use_resume |= ur;

    if trigger_generate {
        draft_trigger_generation(
            ctx,
            state,
            store,
            ai_client,
            ai_cfg,
            rt,
            use_resume,
            genre_label,
        );
    }

    if state.bubble_popover_open {
        draft_bubble_popover(ctx, state, &pool_counts);
    }

    draft_pipeline_and_raw_json(ui, state);

    ui.add_space(6.0);

    let trigger_chat_send = draft_chat_ui(ctx, ui, state, img_cnt, &mut action);
    if trigger_chat_send {
        draft_chat_send(ctx, state, ai_client, ai_cfg, rt, trigger_chat_send);
    }

    let _ = Modifiers::COMMAND;
    action
}

fn draft_params_frame(
    ui: &mut Ui,
    state: &mut WorkshopState,
    pool_counts: &PoolKindCounts,
    genre_label: &str,
) -> (bool, bool) {
    let Some(proj) = state.active_project.as_ref() else {
        return (false, false);
    };
    let mut trigger_generate = false;
    let mut use_resume = false;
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
                .add_enabled(
                    !state.busy,
                    egui::Button::new("🚀 生成章节草稿 (Ctrl+Enter)"),
                )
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
                ui.colored_label(
                    BRAND_TEAL,
                    RichText::new("🪐 AI Orbit 聚焦:").small().strong(),
                );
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
    (trigger_generate, use_resume)
}

#[allow(clippy::too_many_arguments)]
fn draft_trigger_generation(
    ctx: &Context,
    state: &mut WorkshopState,
    store: &CourseStore,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
    use_resume: bool,
    genre_label: &str,
) {
    let Some(proj) = state.active_project.as_ref() else {
        return;
    };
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

fn draft_bubble_popover(ctx: &Context, state: &mut WorkshopState, pool_counts: &PoolKindCounts) {
    let Some(proj) = state.active_project.as_ref() else {
        return;
    };
    // Interactive Bubble Pool Popover window
    if state.bubble_popover_open {
        let mut pop_open = state.bubble_popover_open;
        let p_pop = palette(ctx);
        responsive_window(
            format!("Grounded 气泡池 ({} 项)", pool_counts.total),
            ctx,
            [440.0, 280.0],
        )
        .open(&mut pop_open)
        .show(ctx, |ui| {
            ui.label(
                RichText::new(format!(
                    "词汇 {} · 表达 {} · 语法 {}（点击气泡加入/移除 AI Orbit 重点聚焦）",
                    pool_counts.vocab, pool_counts.expressions, pool_counts.grammar
                ))
                .small()
                .color(p_pop.text_muted),
            );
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
                                    readable_tint_fg(p_pop.domain_workshop, p_pop.is_dark())
                                } else {
                                    p_pop.text_secondary
                                }),
                        )
                        .fill(if focused {
                            p_pop.soft_chip_bg(p_pop.domain_workshop)
                        } else {
                            p_pop.bg_surface
                        })
                        .stroke(egui::Stroke::new(
                            1.0_f32,
                            if focused {
                                crate::theme::soft_tint(p_pop.domain_workshop, 90)
                            } else {
                                p_pop.border_subtle
                            },
                        ));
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
}

fn draft_pipeline_and_raw_json(ui: &mut Ui, state: &mut WorkshopState) {
    let Some(proj) = state.active_project.as_mut() else {
        return;
    };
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
        ui.toggle_value(&mut state.raw_json_open, "原始草稿 JSON 编辑器");
        if state.raw_json_open {
            inset_panel(ui, |ui| {
                if state.raw_json_buf.is_empty() {
                    if let Some(ref d) = proj.draft_section_json {
                        state.raw_json_buf = serde_json::to_string_pretty(d).unwrap_or_default();
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if secondary_button(ui, Some(Icon::RefreshCw), "从草稿重载").clicked() {
                        if let Some(ref d) = proj.draft_section_json {
                            state.raw_json_buf =
                                serde_json::to_string_pretty(d).unwrap_or_default();
                        }
                    }
                    if primary_button(ui, Some(Icon::Check), "解析并写回草稿").clicked() {
                        match serde_json::from_str::<Value>(&state.raw_json_buf) {
                            Ok(val) => {
                                proj.set_draft_preserving_previous(val);
                                let _ = proj.save_to_dir(&state.projects_root);
                                state.draft_rev = state.draft_rev.wrapping_add(1);
                                state.status_notice =
                                    Some(("已手改并写回草稿 JSON".to_string(), false));
                            }
                            Err(e) => {
                                state.status_notice = Some((format!("JSON 解析失败: {e}"), true));
                            }
                        }
                    }
                });
                ui.add_space(4.0);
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
    }
}

fn draft_chat_ui(
    ctx: &Context,
    ui: &mut Ui,
    state: &mut WorkshopState,
    img_cnt: usize,
    action: &mut WorkshopAction,
) -> bool {
    let Some(proj) = state.active_project.as_ref() else {
        return false;
    };
    let mut trigger_chat_send = false;
    // Streaming chat area + Expand button
    responsive_action_row(
        ui,
        420.0,
        |ui| {
            ui.label(
                RichText::new("AI 教研共创对话（支持多图/文档，共识自动注入草稿生成）")
                    .small()
                    .color(palette(ui.ctx()).text_muted),
            );
        },
        |ui| {
            if secondary_button(ui, Some(Icon::Maximize2), "放大对话").clicked() {
                state.chat_expanded = true;
            }
        },
    );

    let p = crate::theme::palette(ui.ctx());
    if !state.chat_expanded {
        let inline_h = flexible_scroll_height(ui, 120.0, 140.0).min(260.0);
        render_chat_scroll_virtualized(
            ui,
            "workshop_chat_scroll",
            inline_h,
            &proj.chat_history,
            &state.streaming_reply,
            &p,
            &mut state.chat_heights_inline,
            &mut state.chat_width_bucket_inline,
        );
    } else {
        inset_panel(ui, |ui| {
            ui.weak("对话已在放大窗口中打开...");
        });
    }

    // Interactive ChatExpand full modal (with live input + send!)
    if state.chat_expanded {
        let mut exp_open = state.chat_expanded;
        responsive_window("教研共创对话", ctx, [760.0, 560.0])
            .open(&mut exp_open)
            .resizable(true)
            .show(ctx, |ui| {
                let msg_h = flexible_scroll_height(ui, 56.0, 120.0);
                render_chat_scroll_virtualized(
                    ui,
                    "workshop_chat_expanded_scroll",
                    msg_h,
                    &proj.chat_history,
                    &state.streaming_reply,
                    &p,
                    &mut state.chat_heights_modal,
                    &mut state.chat_width_bucket_modal,
                );
                ui.separator();
                ui.horizontal(|ui| {
                    let input_w = clamped_field_width(ui, 660.0, 74.0);
                    let resp = ui.add(
                        TextEdit::singleline(&mut state.chat_input)
                            .hint_text("输入消息并按 Enter 发送...")
                            .desired_width(input_w),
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
        if !state.attachments.is_empty() {
            ui.weak(format!(
                "已附 {} 项（含 {} 图）:",
                state.attachments.len(),
                img_cnt
            ));
        }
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
                spawn_attachment_load(state.tx.clone(), path);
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
                        *action = WorkshopAction::TriggerOcrFile(sp.clone());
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

    // Attachment preview modal (borrows &state.attachments[aidx] without cloning multi-MB base64!)
    if let Some(aidx) = state.preview_attachment_idx {
        let mut close_att = false;
        if let Some(att) = state.attachments.get(aidx) {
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
                                *action = WorkshopAction::TriggerOcrFile(sp.clone());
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
                close_att = true;
            }
        } else {
            close_att = true;
        }
        if close_att {
            state.preview_attachment_idx = None;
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
    trigger_chat_send
}

fn draft_chat_send(
    ctx: &Context,
    state: &mut WorkshopState,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
    trigger_chat_send: bool,
) {
    let Some(proj) = state.active_project.as_mut() else {
        return;
    };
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
                text.push_str(&format!(
                    "\n[附带文档 {}]:\n{}\n",
                    a.name, a.data_url_or_text
                ));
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
}

#[allow(clippy::too_many_arguments)]
fn render_chat_scroll_virtualized(
    ui: &mut Ui,
    id_salt: &str,
    max_height: f32,
    history: &[ChatMessage],
    streaming_reply: &str,
    p: &crate::theme::TurnaPalette,
    heights: &mut Vec<f32>,
    width_bucket: &mut i32,
) {
    let w_bucket = (ui.available_width() / 16.0).round() as i32;
    if *width_bucket != w_bucket || heights.len() != history.len() {
        *width_bucket = w_bucket;
        *heights = vec![68.0; history.len()];
    }
    ScrollArea::vertical()
        .max_height(max_height)
        .id_salt(id_salt)
        .show_viewport(ui, |ui, viewport| {
            let content_top = ui.cursor().min.y;
            let spacing_y = ui.spacing().item_spacing.y;
            let overscan = 180.0_f32;
            let avail_w = ui.available_width().max(1.0);
            for (i, m) in history.iter().enumerate() {
                let est_h = heights.get(i).copied().unwrap_or(68.0);
                let local_y = ui.cursor().min.y - content_top;
                if local_y + est_h < viewport.min.y - overscan
                    || local_y > viewport.max.y + overscan
                {
                    ui.allocate_exact_size(
                        egui::vec2(avail_w, (est_h - spacing_y).max(0.0)),
                        egui::Sense::hover(),
                    );
                    continue;
                }
                let is_user = m.role == "user";
                let (fill, title) = if is_user {
                    (p.soft_surface(p.accent), "你")
                } else {
                    (p.bg_surface, "Turna AI")
                };
                let start_y = ui.cursor().min.y;
                ui.push_id(i, |ui| {
                    egui::Frame::new()
                        .fill(fill)
                        .stroke(egui::Stroke::new(1.0_f32, p.border_subtle))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.label(RichText::new(title).size(11.5).strong().color(if is_user {
                                p.accent_text
                            } else {
                                p.text_secondary
                            }));
                            ui.label(&m.content);
                        });
                    ui.add_space(6.0);
                });
                let measured_h = (ui.cursor().min.y - start_y).max(32.0);
                if let Some(slot) = heights.get_mut(i) {
                    *slot = measured_h;
                }
            }
            if !streaming_reply.is_empty() {
                egui::Frame::new()
                    .fill(p.soft_surface(p.domain_workshop))
                    .stroke(egui::Stroke::new(1.0_f32, p.border_subtle))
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
        });
}

impl WorkshopState {
    fn ensure_stage4_draft_cache(&mut self) {
        let Some(proj) = self.active_project.as_ref() else {
            return;
        };
        let has_draft = proj.draft_section_json.is_some();
        let s4 = &mut self.stage4_cache;
        let hit = s4.draft_valid
            && s4.project_id == proj.id
            && s4.draft_rev == self.draft_rev
            && s4.knowledge_rev == self.knowledge_rev
            && s4.has_draft == has_draft;
        if hit {
            return;
        }
        s4.project_id.clear();
        s4.project_id.push_str(&proj.id);
        s4.draft_rev = self.draft_rev;
        s4.knowledge_rev = self.knowledge_rev;
        s4.has_draft = has_draft;
        s4.spiral = None;
        s4.merge_analysis = None;
        s4.hygiene = None;
        s4.hygiene_line.clear();
        s4.quality = None;
        s4.coverage = None;
        s4.lesson_item_counts.clear();

        if let Some(ref draft_val) = proj.draft_section_json {
            match parse_section_draft(draft_val) {
                Ok(sec) => {
                    let hygiene = probe_section_hygiene(&sec);
                    s4.hygiene_line = format_hygiene_line(&hygiene);
                    s4.hygiene = Some(hygiene);
                    s4.quality = Some(score_section_quality(&sec));
                    let pool_json = proj.grounded_pool_json();
                    s4.coverage = Some(compute_draft_coverage(&sec, &pool_json));
                    s4.lesson_item_counts = sec
                        .units
                        .iter()
                        .map(|u| u.lessons.iter().map(|l| l.item_count()).collect())
                        .collect();
                    s4.parsed_section = Some(Ok(sec));
                }
                Err(e) => {
                    s4.parsed_section = Some(Err(e.to_string()));
                }
            }
        } else {
            s4.parsed_section = None;
        }
        s4.draft_valid = true;
    }

    fn ensure_stage4_merge_analysis(&mut self, store: &CourseStore) {
        if !store.is_loaded() || self.import_target_mode != ImportTargetMode::Section {
            return;
        }
        let store_rev = store.revision();
        let strat = self.import_strategy;
        let mode = self.import_target_mode;
        let s4 = &mut self.stage4_cache;
        let hit = matches!(
            &s4.merge_analysis,
            Some(m) if m.store_rev == store_rev && m.strategy == strat && m.target_mode == mode
        );
        if hit {
            return;
        }
        let Some(Ok(ref sec)) = s4.parsed_section else {
            return;
        };
        let preview = preview_section_merge(&store.bundle, sec, strat);
        let merge_errs = validate_section_for_merge(&store.bundle, sec, false);
        let detailed_plan = build_section_merge_plan(&store.bundle, sec, strat);
        s4.merge_analysis = Some(CachedMergeAnalysis {
            store_rev,
            strategy: strat,
            target_mode: mode,
            preview,
            merge_errs,
            detailed_plan,
        });
    }

    fn ensure_stage4_bulk_preview(&mut self, store: &CourseStore) {
        let Some(proj) = self.active_project.as_ref() else {
            return;
        };
        let store_rev = store.revision();
        let strat = self.import_strategy;
        let hit = matches!(
            &self.stage4_cache.bulk_preview,
            Some(b)
                if b.project_id == proj.id
                    && b.chapters_rev == self.chapters_rev
                    && b.knowledge_rev == self.knowledge_rev
                    && b.store_rev == store_rev
                    && b.strategy == strat
                    && b.level == self.level
                    && b.template == self.template
        );
        if hit {
            return;
        }
        let sections = convert_chapters_to_sections(proj, &self.level, &self.template);
        let plan = plan_bulk_import(&store.bundle, &sections, strat);
        self.stage4_cache.bulk_preview = Some(CachedBulkPreview {
            project_id: proj.id.clone(),
            chapters_rev: self.chapters_rev,
            knowledge_rev: self.knowledge_rev,
            store_rev,
            strategy: strat,
            level: self.level.clone(),
            template: self.template.clone(),
            sections,
            plan,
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
                    state.bump_draft_rev();
                    state.status_notice = Some((notice, false));
                }
            }
        }
        DiffDialogOutcome::Cancelled => {
            state.pending_stage4_update = None;
        }
        DiffDialogOutcome::None => {}
    }

    let Some(proj_meta) = state.active_project.as_ref().map(|p| {
        (
            !p.chapters.is_empty(),
            p.draft_section_json.is_some(),
            p.previous_draft_json.is_some(),
            p.target_lang.clone(),
            p.source_lang.clone(),
        )
    }) else {
        return WorkshopAction::None;
    };
    let (has_chapters, has_draft, has_prev_draft, target_lang, source_lang) = proj_meta;
    let mut action = WorkshopAction::None;

    // Allow bulk chapter import directly even when no single AI draft exists (ZERO proj.clone()!)
    if !has_draft {
        ui.weak("尚未生成 AI 章节草稿，请先在「③ 草稿」阶段生成章节 JSON。");
        if has_chapters && store.is_loaded() {
            ui.add_space(6.0);
            if let Some(act) = render_bulk_import_controls(ui, store, state) {
                action = act;
            }
        }
        return action;
    }
    state.ensure_stage4_draft_cache();

    let mut triggers = import_stage_toolbar(
        ctx,
        ui,
        store,
        state,
        &target_lang,
        has_prev_draft,
        &mut action,
    );
    import_diff_modal(ctx, state);

    ui.add_space(4.0);

    let mut import_click: Option<Stage4ImportClick> = None;

    responsive_two_col(ui, 680.0, |ui, col| {
        if col == 0 {
            import_left_column(ui, state, &mut triggers);
        } else {
            import_click = import_right_column(ui, store, state, has_chapters, &mut action);
        }
    });

    if let Some(click) = import_click {
        if let Some(act) = apply_stage4_import_click(store, state, click) {
            action = act;
        }
    }

    dispatch_import_stage_async(
        ctx,
        state,
        ai_client,
        ai_cfg,
        rt,
        triggers,
        target_lang,
        source_lang,
    );

    let _ = json!({});
    action
}

enum Stage4ImportClick {
    IntoExistingUnit,
    IntoExistingSection,
    SectionMerge,
}

#[derive(Default)]
struct ImportStageTriggers {
    regen_unit: Option<(Section, String)>,
    regen_lesson: Option<(Section, String, String)>,
    ai_fix_val: Option<Section>,
    ai_fix_quality: Option<(Section, String)>,
    clean_stubs: Option<Section>,
    do_restore_prev: bool,
}

#[allow(clippy::too_many_arguments)]
fn import_stage_toolbar(
    ctx: &Context,
    ui: &mut Ui,
    store: &CourseStore,
    state: &mut WorkshopState,
    target_lang: &str,
    has_prev_draft: bool,
    action: &mut WorkshopAction,
) -> ImportStageTriggers {
    let mut triggers = ImportStageTriggers::default();
    let mut new_diff_modal: Option<String> = None;
    // Stage 4 action toolbar (reads cached parsed_section, hygiene, quality — ZERO per-frame parse/probe/score!)
    if let Some(Ok(ref sec)) = state.stage4_cache.parsed_section {
        let busy = state.busy;
        let stub_cnt = state
            .stage4_cache
            .hygiene
            .as_ref()
            .map(|h| h.placeholder_count + h.needs_review_count)
            .unwrap_or(0);
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("🌐 网页预览草稿").clicked() {
                if store.bundle.sections.iter().any(|s| s.id == sec.id) {
                    *action = WorkshopAction::OpenWebPreview(sec.id.clone());
                } else {
                    let html = turna_media::render_section_preview_html_with_vocab(
                        sec,
                        target_lang,
                        &store.bundle.vocab,
                        false,
                    );
                    let out_path =
                        std::env::temp_dir().join(format!("turna_draft_{}.html", sec.id));
                    if std::fs::write(&out_path, html).is_ok() {
                        let uri =
                            format!("file:///{}", out_path.to_string_lossy().replace('\\', "/"));
                        ctx.open_url(egui::OpenUrl::new_tab(uri));
                    }
                }
            }
            if ui.small_button("🔍 对比同 ID 现有章节").clicked() {
                if let Some(existing) = store.bundle.sections.iter().find(|s| s.id == sec.id) {
                    let rep = diff_sections(existing, sec);
                    let lines: Vec<String> = rep
                        .entries
                        .iter()
                        .take(60)
                        .map(|e| format!("[{:?}] {} ({}) — {}", e.kind, e.label, e.id, e.detail))
                        .collect();
                    new_diff_modal = Some(if lines.is_empty() {
                        "与现有章节完全一致，无差异。".to_string()
                    } else {
                        lines.join("\n")
                    });
                } else {
                    new_diff_modal = Some(format!(
                        "当前课程中尚无同 ID 章节 `{}`，将作为全新章节导入。",
                        sec.id
                    ));
                }
            }
            if ui
                .add_enabled(!busy, egui::Button::new("🔧 AI 修正校验错误"))
                .clicked()
            {
                triggers.ai_fix_val = Some(sec.clone());
            }
            if ui
                .add_enabled(!busy, egui::Button::new("✨ AI 质量精修"))
                .clicked()
            {
                let hints: Vec<String> = state
                    .stage4_cache
                    .quality
                    .as_ref()
                    .map(|q| {
                        q.dimensions
                            .iter()
                            .filter_map(|d| {
                                d.fix_hint.as_ref().map(|h| format!("[{}] {}", d.label, h))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                triggers.ai_fix_quality = Some((
                    sec.clone(),
                    if hints.is_empty() {
                        "提升整体题型多样性、干扰项质量与例句地道性".to_string()
                    } else {
                        hints.join("；")
                    },
                ));
            }
            if stub_cnt > 0
                && ui
                    .add_enabled(!busy, egui::Button::new(format!("🧹 清待补 ({stub_cnt})")))
                    .clicked()
            {
                triggers.clean_stubs = Some(sec.clone());
            }
            if has_prev_draft && ui.small_button("↩ 恢复上一版草稿").clicked() {
                triggers.do_restore_prev = true;
            }
            if let Some(ref imported) = state.last_imported_node {
                if ui.small_button("🎓 去教师模式试做").clicked() {
                    *action = WorkshopAction::JumpToTeacher(imported.clone());
                }
            }
        });
        ui.weak(format!("资源卫生探针：{}", state.stage4_cache.hygiene_line));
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
    if let Some(diff_txt) = new_diff_modal {
        state.draft_diff_modal = Some(diff_txt);
    }
    triggers
}

fn import_diff_modal(ctx: &Context, state: &mut WorkshopState) {
    let mut close_diff_modal = false;
    if let Some(ref diff_txt) = state.draft_diff_modal {
        let mut open = true;
        responsive_window("草稿结构 Diff 对比", ctx, [600.0, 380.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ScrollArea::vertical().show(ui, |ui| {
                    ui.monospace(diff_txt.as_str());
                });
            });
        if !open {
            close_diff_modal = true;
        }
    }
    if close_diff_modal {
        state.draft_diff_modal = None;
    }
}

fn import_left_column(ui: &mut Ui, state: &mut WorkshopState, triggers: &mut ImportStageTriggers) {
    let p_imp = palette(ui.ctx());
    // Left: draft outline + Grounded Coverage + 6-dim quality drilldown (spiral lazy!) + local regen
    ui.label(
        RichText::new("质量钻取、覆盖率与局部重生")
            .strong()
            .color(p_imp.text),
    );
    if !state.last_explanation.is_empty() {
        ui.label(&state.last_explanation);
        ui.separator();
    }
    let busy = state.busy;
    let regen_instruction = &mut state.regen_instruction;
    let s4 = &mut state.stage4_cache;
    match s4.parsed_section.as_ref() {
        Some(Ok(sec)) => {
            if let Some(ref q) = s4.quality {
                ui.colored_label(
                    if q.mean >= 0.7 {
                        p_imp.success
                    } else {
                        p_imp.warn
                    },
                    format!(
                        "6 维均分：{:.0}% · {} 课（空 {}）· {} 种题型",
                        q.mean * 100.0,
                        q.lesson_count,
                        q.empty_lessons,
                        q.unique_interaction_types
                    ),
                );
            }
            if let Some(ref cov) = s4.coverage {
                if cov.pool_total > 0 {
                    ui.label(format!(
                        "Grounded 覆盖率：{}/{} ({:.0}%) · 精准度 {:.0}% · 池外新词 {}",
                        cov.covered_count,
                        cov.pool_total,
                        cov.coverage_ratio * 100.0,
                        cov.draft_precision * 100.0,
                        cov.new_tagged
                    ));
                    if !cov.missing_terms.is_empty() {
                        ui.weak(format!(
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
            }

            // 6-dimension drilldown + LAZY unit spiral report (computed ONLY when expanded!)
            let quality_ref = s4.quality.as_ref();
            let spiral_slot = &mut s4.spiral;
            egui::CollapsingHeader::new("6 维明细与教学法提示")
                .id_salt("stage4_6dim_drill")
                .show(ui, |ui| {
                    if let Some(q) = quality_ref {
                        for d in &q.dimensions {
                            ui.horizontal_wrapped(|ui| {
                                ui.strong(format!("{}: {:.0}%", d.label, d.score * 100.0));
                                if let Some(ref h) = d.fix_hint {
                                    ui.colored_label(p_imp.warn, h);
                                }
                            });
                        }
                    }
                    let spiral = spiral_slot.get_or_insert_with(|| evaluate_unit_spiral(sec));
                    if !spiral.unsurfaced.is_empty() {
                        let prev: Vec<&str> = spiral
                            .unsurfaced
                            .iter()
                            .take(6)
                            .map(|w| w.term.as_str())
                            .collect();
                        ui.colored_label(
                            p_imp.warn,
                            format!(
                                "螺旋复现缺口 ({} 词未复现)：{}",
                                spiral.unsurfaced.len(),
                                prev.join("、")
                            ),
                        );
                    }
                    if let Some(q) = quality_ref {
                        for iss in q.issues.iter().take(10) {
                            ui.weak(format!("• [{}] {}", iss.lesson_id, iss.message));
                        }
                    }
                });

            ui.horizontal_wrapped(|ui| {
                ui.weak("局部重生指令:");
                let rw = clamped_field_width(ui, 220.0, 20.0);
                ui.add(TextEdit::singleline(regen_instruction).desired_width(rw));
            });
            ui.separator();
            ScrollArea::vertical()
                .max_height(220.0)
                .id_salt("draft_outline_scroll")
                .show(ui, |ui| {
                    ui.strong(format!("{} ({})", sec.name, sec.id));
                    for (u_i, u) in sec.units.iter().enumerate() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!("  {} ({} 课)", u.name, u.lessons.len()));
                            if ui
                                .add_enabled(!busy, egui::Button::new("重生单元").small())
                                .clicked()
                            {
                                triggers.regen_unit = Some((sec.clone(), u.id.clone()));
                            }
                        });
                        for (l_i, l) in u.lessons.iter().enumerate() {
                            let ic = s4
                                .lesson_item_counts
                                .get(u_i)
                                .and_then(|v| v.get(l_i))
                                .copied()
                                .unwrap_or(0);
                            ui.horizontal_wrapped(|ui| {
                                ui.weak(format!(
                                    "      {} [{}] ({} 题)",
                                    l.name,
                                    l.template_type().label(),
                                    ic
                                ));
                                if ui
                                    .add_enabled(!busy, egui::Button::new("重生").small())
                                    .clicked()
                                {
                                    triggers.regen_lesson =
                                        Some((sec.clone(), u.id.clone(), l.id.clone()));
                                }
                            });
                        }
                    }
                });
        }
        Some(Err(e)) => {
            ui.colored_label(p_imp.danger, format!("草稿 JSON 结构异常：{e}"));
        }
        None => {}
    }
}

fn import_right_column(
    ui: &mut Ui,
    store: &mut CourseStore,
    state: &mut WorkshopState,
    has_chapters: bool,
    action: &mut WorkshopAction,
) -> Option<Stage4ImportClick> {
    let p_imp = palette(ui.ctx());
    let mut import_click: Option<Stage4ImportClick> = None;
    // Right: Mutually-exclusive 3-way ImportTargetMode + cached merge preview/validation/plan + lazy bulk import
    ui.label(
        RichText::new("幂等合并目标与导入")
            .strong()
            .color(p_imp.text),
    );
    ui.horizontal_wrapped(|ui| {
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
        ui.horizontal_wrapped(|ui| {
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
            if !units_for_sec
                .iter()
                .any(|(id, _)| id == &state.target_unit_id)
            {
                state.target_unit_id = units_for_sec
                    .first()
                    .map(|(id, _)| id.clone())
                    .unwrap_or_default();
            }
            ui.horizontal_wrapped(|ui| {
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
        ui.horizontal_wrapped(|ui| {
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
        ui.radio_value(
            &mut state.import_strategy,
            ImportStrategy::AppendAsNew,
            "作为新 Section 追加（冲突 ID 自动改写）",
        );
        ui.radio_value(
            &mut state.import_strategy,
            ImportStrategy::SkipExisting,
            "跳过已存在 Section（若同 ID 已存在则忽略）",
        );
        ui.radio_value(
            &mut state.import_strategy,
            ImportStrategy::MergeSkipExisting,
            "并入同 ID Section（跳过已有 Unit/Lesson）",
        );
        ui.radio_value(
            &mut state.import_strategy,
            ImportStrategy::MergeOverwriteExisting,
            "并入同 ID Section（覆盖同 ID Unit/Lesson）",
        );
        ui.radio_value(
            &mut state.import_strategy,
            ImportStrategy::ForceReplace,
            "整节强制替换（覆盖同 ID Section）",
        );
    }
    ui.separator();

    if !store.is_loaded() {
        ui.colored_label(
            p_imp.warn,
            "请先在主窗口打开或新建一个课程目录，再执行导入。",
        );
    } else {
        state.ensure_stage4_merge_analysis(store);
        let has_parsed_ok = matches!(state.stage4_cache.parsed_section, Some(Ok(_)));
        if let Some(Ok(ref sec)) = state.stage4_cache.parsed_section {
            match state.import_target_mode {
                ImportTargetMode::IntoExistingUnit => {
                    let lesson_cnt: usize = sec.units.iter().map(|u| u.lessons.len()).sum();
                    ui.label(format!(
                                "将提取草稿中的 {lesson_cnt} 节课时并追加至 `{}` / `{}`，并自动合并内嵌词汇/表达/语法。",
                                state.target_section_id, state.target_unit_id
                            ));
                    ui.add_space(6.0);
                    if ui
                        .add_enabled_ui(
                            !state.target_section_id.is_empty() && !state.target_unit_id.is_empty(),
                            |ui| {
                                primary_button(ui, Some(Icon::Check), "导入课时至目标 Unit")
                                    .clicked()
                            },
                        )
                        .inner
                    {
                        import_click = Some(Stage4ImportClick::IntoExistingUnit);
                    }
                }
                ImportTargetMode::IntoExistingSection => {
                    let unit_cnt = sec.units.len();
                    ui.label(format!(
                                "将提取草稿中的 {unit_cnt} 个单元并入现有章节 `{}`，并自动合并内嵌词汇/表达/语法。",
                                state.target_section_id
                            ));
                    ui.add_space(6.0);
                    if ui
                        .add_enabled_ui(!state.target_section_id.is_empty(), |ui| {
                            primary_button(ui, Some(Icon::Check), "导入单元至目标 Section")
                                .clicked()
                        })
                        .inner
                    {
                        import_click = Some(Stage4ImportClick::IntoExistingSection);
                    }
                }
                ImportTargetMode::Section => {
                    if let Some(ref ma) = state.stage4_cache.merge_analysis {
                        let preview = &ma.preview;
                        let merge_errs = &ma.merge_errs;
                        let detailed_plan = &ma.detailed_plan;
                        ui.label(format!(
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
                        if detailed_plan.target_section_id.is_some()
                            && (!detailed_plan.unit_plans.is_empty())
                        {
                            egui::CollapsingHeader::new(format!(
                                "单元 / 课时冲突明细（词+{} 表达+{} 语法+{}）",
                                detailed_plan.words_to_add,
                                detailed_plan.expressions_to_add,
                                detailed_plan.grammar_to_add
                            ))
                            .id_salt("workshop_unit_lesson_conflict_plan")
                            .show(ui, |ui| {
                                let badge = |act: MergeItemAction| -> (&'static str, Color32) {
                                    match act {
                                        MergeItemAction::Add => ("新增", p_imp.success),
                                        MergeItemAction::Replace => ("覆盖", p_imp.warn),
                                        MergeItemAction::Skip => ("跳过", p_imp.text_muted),
                                    }
                                };
                                for up in &detailed_plan.unit_plans {
                                    let (ulbl, ucol) = badge(up.action);
                                    ui.horizontal_wrapped(|ui| {
                                        soft_badge(ui, ulbl, ucol);
                                        ui.strong(format!("{} ({})", up.unit_name, up.unit_id));
                                    });
                                    for lp in &up.lesson_plans {
                                        let (llbl, lcol) = badge(lp.action);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.add_space(16.0);
                                            soft_badge(ui, llbl, lcol);
                                            ui.weak(format!(
                                                "{} ({})",
                                                lp.lesson_name, lp.lesson_id
                                            ));
                                        });
                                    }
                                }
                            });
                        }
                        if !merge_errs.is_empty() {
                            ui.colored_label(
                                p_imp.warn,
                                format!(
                                    "合并前校验发现 {} 项问题（如：{}）",
                                    merge_errs.len(),
                                    merge_errs[0]
                                ),
                            );
                        }
                        ui.add_space(6.0);
                        if primary_button(ui, Some(Icon::Check), "确认导入到当前课程并合并内嵌资源")
                            .clicked()
                        {
                            import_click = Some(Stage4ImportClick::SectionMerge);
                        }
                    }
                }
            }
        }
        if has_parsed_ok && has_chapters {
            ui.add_space(6.0);
            ui.separator();
            if let Some(act) = render_bulk_import_controls(ui, store, state) {
                *action = act;
            }
        }
    }
    import_click
}

fn apply_stage4_import_click(
    store: &mut CourseStore,
    state: &mut WorkshopState,
    click: Stage4ImportClick,
) -> Option<WorkshopAction> {
    let mut action: Option<WorkshopAction> = None;
    if let Some(Ok(mut sec)) = state.stage4_cache.parsed_section.clone() {
        let overwrite = state.import_strategy == ImportStrategy::MergeOverwriteExisting;
        match click {
            Stage4ImportClick::IntoExistingUnit => {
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
                action = Some(WorkshopAction::JumpToEditor(node));
            }
            Stage4ImportClick::IntoExistingSection => {
                let (v_add, e_add, g_add) =
                    merge_section_resources_into_bundle(&mut store.bundle, &mut sec);
                let (added_units, replaced_units) =
                    apply_units_into_section(store, &state.target_section_id, sec, overwrite);
                let node = SelectedNode::Section(state.target_section_id.clone());
                state.last_imported_node = Some(node.clone());
                state.status_notice = Some((
                        format!(
                            "已将单元并入 `{}`（Units +{added_units}/覆{replaced_units}，资源 词+{v_add}/表+{e_add}/语+{g_add}）",
                            state.target_section_id,
                        ),
                        false,
                    ));
                action = Some(WorkshopAction::JumpToEditor(node));
            }
            Stage4ImportClick::SectionMerge => {
                let (v_add, e_add, g_add) =
                    merge_section_resources_into_bundle(&mut store.bundle, &mut sec);
                let (sid, _) = apply_section_merge(store, sec, state.import_strategy);
                let node = SelectedNode::Section(sid.clone());
                state.last_imported_node = Some(node.clone());
                state.status_notice = Some((
                        format!(
                            "已导入章节 `{sid}` 并合入资源（词+{v_add} 表达+{e_add} 语法+{g_add}），可前往教师模式试做或 Ctrl+S 保存。"
                        ),
                        false,
                    ));
                action = Some(WorkshopAction::JumpToEditor(node));
            }
        }
    }
    action
}

#[allow(clippy::too_many_arguments)]
fn dispatch_import_stage_async(
    ctx: &Context,
    state: &mut WorkshopState,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
    triggers: ImportStageTriggers,
    target_lang: String,
    source_lang: String,
) {
    let ImportStageTriggers {
        regen_unit: trigger_regen_unit,
        regen_lesson: trigger_regen_lesson,
        ai_fix_val: trigger_ai_fix_val,
        ai_fix_quality: trigger_ai_fix_quality,
        clean_stubs: trigger_clean_stubs,
        do_restore_prev,
    } = triggers;
    if do_restore_prev {
        let mut restored = false;
        if let Some(proj) = &mut state.active_project {
            if proj.restore_previous_draft() {
                let _ = proj.save_to_dir(&state.projects_root);
                restored = true;
            }
        }
        if restored {
            state.bump_draft_rev();
            state.status_notice = Some(("已恢复上一版草稿".to_string(), false));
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
}

fn render_bulk_import_controls(
    ui: &mut Ui,
    store: &mut CourseStore,
    state: &mut WorkshopState,
) -> Option<WorkshopAction> {
    let mut action = None;
    let chap_count = state
        .active_project
        .as_ref()
        .map(|p| p.chapters.len())
        .unwrap_or(0);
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
                .small_button(format!("📦 直接批量导入全部 {chap_count} 章（单步 Undo）"))
                .clicked()
        {
            if let Some(proj) = state.active_project.as_ref() {
                let sections = convert_chapters_to_sections(proj, &state.level, &state.template);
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
        }
    });

    if state.show_bulk_preview {
        state.ensure_stage4_bulk_preview(store);
        let mut confirm_bulk_import = false;
        if let Some(ref bulk) = state.stage4_cache.bulk_preview {
            let plan = &bulk.plan;
            let err_cnt = plan.total_errors();
            let sec_count = bulk.sections.len();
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
                        "✅ 确认导入全部 {sec_count} 章到当前课程（单步 Undo）"
                    ))
                    .clicked()
                {
                    confirm_bulk_import = true;
                }
            });
        }
        if confirm_bulk_import {
            if let Some(bulk) = state.stage4_cache.bulk_preview.take() {
                let results = apply_bulk_import(store, bulk.sections, state.import_strategy);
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
        }
    }
    action
}
