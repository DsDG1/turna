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

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;

use base64::Engine as _;
use egui::{Color32, ComboBox, Context, RichText, ScrollArea, TextEdit, Ui};
use serde_json::Value;
use tokio::runtime::Runtime;
use turna_ai::{
    ai_edit_section, ai_fix_section_problems, analyze_extraction_quality, compute_draft_coverage,
    count_pool_kinds, extract_chapter_knowledge, load_last_project_id, load_source_text,
    profile_document, reextract_knowledge_targeted, regenerate_lesson_in_section,
    regenerate_unit_in_section, run_generation_pipeline_with_progress, save_last_project_id,
    score_section_quality, split_chapters_auto, validate_section_with_native, AiClient, AiConfig,
    ChatMessage, DocumentKind, DraftGenerationRequest, ExtractionContext, GenerationMode,
    GenerationSummary, KnowledgeItem, KnowledgePromptTemplates, ModelRole, PipelineStep,
    PromptLibrary, QualityReport, StepStatus, TextbookProject, WorkshopStage,
};
use turna_course_core::{
    apply_lessons_into_unit, apply_section_merge, merge_section_resources_into_bundle,
    parse_section_draft, preview_section_merge, CourseStore, ImportStrategy, Problem, ProblemLevel,
    Section,
};

use crate::settings::AppSettings;
use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::views::SelectedNode;

#[derive(Debug, Clone)]
pub struct WorkshopAttachment {
    pub name: String,
    pub is_image: bool,
    pub data_url_or_text: String,
}

pub enum WorkshopEvent {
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
    BatchChapterDone {
        chapter_idx: usize,
        done: usize,
        total: usize,
        eta_secs: u64,
        items: Vec<KnowledgeItem>,
    },
    BatchAllDone {
        total: usize,
        total_items: usize,
    },
    PipelineProgress(Vec<PipelineStep>),
    PipelineFinished {
        steps: Vec<PipelineStep>,
        section_json: Value,
        quality: Option<QualityReport>,
        summary: GenerationSummary,
        explanation: String,
    },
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

    // Draft params
    pub topic: String,
    pub level: String,
    pub unit_count: usize,
    pub lessons_per_unit: usize,
    pub template: String,
    pub mode: GenerationMode,
    pub extra_prompt: String,
    pub skip_fix: bool,
    pub skip_explain: bool,

    // Prompt library & Stage 3 widgets
    pub prompt_lib_path: PathBuf,
    pub prompt_library: PromptLibrary,
    pub new_tpl_name: String,
    pub attachments: Vec<WorkshopAttachment>,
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
    pub import_strategy: ImportStrategy,
    pub import_into_unit_mode: bool,
    pub target_section_id: String,
    pub target_unit_id: String,
    pub draft_diff_modal: Option<String>,
    pub regen_instruction: String,

    pub busy: bool,
    pub busy_label: String,
    pub status_notice: Option<(String, bool)>,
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
            topic: "咖啡馆点单与问候".to_string(),
            level: "A1".to_string(),
            unit_count: 1,
            lessons_per_unit: 3,
            template: "intro".to_string(),
            mode: GenerationMode::Refine,
            extra_prompt: String::new(),
            skip_fix: false,
            skip_explain: false,
            prompt_lib_path,
            prompt_library,
            new_tpl_name: String::new(),
            attachments: Vec::new(),
            chat_expanded: false,
            bubble_popover_open: false,
            chat_input: String::new(),
            streaming_reply: String::new(),
            pipeline_steps: Vec::new(),
            last_quality: None,
            last_summary: None,
            last_explanation: String::new(),
            import_strategy: ImportStrategy::AppendAsNew,
            import_into_unit_mode: false,
            target_section_id: String::new(),
            target_unit_id: String::new(),
            draft_diff_modal: None,
            regen_instruction: "请重写本节/本课，提高题型多样性与例句地道性".to_string(),
            busy: false,
            busy_label: String::new(),
            status_notice: None,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            rx,
            tx,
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
                WorkshopEvent::BatchAllDone { total, total_items } => {
                    self.busy = false;
                    if let Some(proj) = &mut self.active_project {
                        proj.stage = WorkshopStage::Knowledge;
                        let _ = proj.save_to_dir(&self.projects_root);
                    }
                    self.status_notice = Some((
                        format!("全部 {total} 章批量抽取完成：共 {total_items} 条知识点"),
                        false,
                    ));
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

/// Render the AI Course Workshop. Returns `Some(SelectedNode)` if user imported & chose to jump.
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
) -> Option<SelectedNode> {
    state.poll_events();
    if state.busy {
        ctx.request_repaint();
    }

    if state.active_project.is_none() {
        show_project_library(ui, state);
        return None;
    }

    let mut jump: Option<SelectedNode> = None;

    // Header: Back to library + 4-stage indicator buttons
    ui.horizontal(|ui| {
        if ui.button("← 项目库").clicked() {
            if let Some(proj) = state.active_project.take() {
                let _ = proj.save_to_dir(&state.projects_root);
                state.projects = TextbookProject::load_all(&state.projects_root);
            }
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

    let stage = state.active_project.as_ref()?.stage;

    match stage {
        WorkshopStage::Materials => {
            show_materials_stage(ctx, ui, state, settings, ai_client, ai_cfg, rt);
        }
        WorkshopStage::Knowledge => {
            show_knowledge_stage(ctx, ui, store, state, settings, ai_client, ai_cfg, rt);
        }
        WorkshopStage::Draft => {
            show_draft_stage(ctx, ui, state, ai_client, ai_cfg, rt);
        }
        WorkshopStage::Import => {
            jump = show_import_stage(ctx, ui, store, state, ai_client, ai_cfg, rt);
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

    jump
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
    ui.horizontal_wrapped(|ui| {
        if ui.button("📂 载入/替换教材 (.md / .txt / .docx / .pdf)").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("教材文档", &["md", "txt", "docx", "pdf"])
                .pick_file()
            {
                match load_source_text(&path) {
                    Ok(text) => {
                        proj.profile = Some(profile_document(&text));
                        proj.chapters = split_chapters_auto(&text);
                        proj.source_file = Some(path.display().to_string());
                        let _ = proj.save_to_dir(&state.projects_root);
                    }
                    Err(e) => {
                        state.status_notice = Some((format!("读取失败: {e}"), true));
                    }
                }
            }
        }
        if !proj.chapters.is_empty()
            && ui
                .add_enabled(
                    !state.busy,
                    egui::Button::new(format!("⚡ 批量抽取全部 {} 章", proj.chapters.len())),
                )
                .clicked()
        {
            trigger_batch_all = true;
        }
        if let Some(prof) = &proj.profile {
            ui.colored_label(
                BRAND_TEAL,
                format!(
                    "自动识别：{} ({:.0}%) — {}",
                    prof.kind.label(),
                    prof.confidence * 100.0,
                    prof.reason
                ),
            );
        }
    });
    ui.separator();

    let mut trigger_extract: Option<usize> = None;
    ScrollArea::vertical().show(ui, |ui| {
        if proj.chapters.is_empty() {
            ui.weak("尚未载入教材章节（空白项目可直接跳至「③ 草稿」阶段）。");
        } else {
            for ch in &proj.chapters {
                let extracted_cnt = proj
                    .knowledge
                    .iter()
                    .filter(|k| k.chapter_idx == ch.idx)
                    .count();
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(BRAND_TEAL, format!("Ch.{}", ch.idx));
                        ui.strong(&ch.title);
                        ui.weak(format!(
                            "({} 字符 · 已抽 {} 条)",
                            ch.markdown.chars().count(),
                            extracted_cnt
                        ));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled(!state.busy, egui::Button::new("🤖 AI 抽取本章知识点"))
                                .clicked()
                            {
                                trigger_extract = Some(ch.idx);
                            }
                        });
                    });
                });
                ui.add_space(4.0);
            }
        }
    });

    let doc_kind = proj
        .profile
        .as_ref()
        .map(|p| p.kind)
        .unwrap_or(DocumentKind::Textbook);
    let resolved_prompt = KnowledgePromptTemplates::resolve_from_settings_map(
        &settings.extraction_prompts,
        &proj.target_lang,
        &proj.source_lang,
        doc_kind,
    );

    if trigger_batch_all {
        let chapters = proj.chapters.clone();
        let client = Arc::clone(ai_client);
        let cfg = ai_cfg.clone();
        let tx = state.tx.clone();
        let ctx_c = ctx.clone();
        let t_lang = proj.target_lang.clone();
        let s_lang = proj.source_lang.clone();
        state.cancel_flag.store(false, Ordering::Relaxed);
        let cancel = Arc::clone(&state.cancel_flag);
        state.busy = true;
        state.busy_label = format!("批量抽取 [0/{}]...", chapters.len());
        rt.spawn(async move {
            let total = chapters.len();
            let started = Instant::now();
            let mut done = 0usize;
            let mut total_items = 0usize;
            for ch in chapters {
                if cancel.load(Ordering::Relaxed) {
                    let _ = tx.send(WorkshopEvent::Error("批量抽取已取消".to_string()));
                    ctx_c.request_repaint();
                    return;
                }
                let ectx = ExtractionContext {
                    target_lang: &t_lang,
                    source_lang: &s_lang,
                    doc_kind,
                    custom_prompt: Some(&resolved_prompt),
                };
                if let Ok((items, _)) =
                    extract_chapter_knowledge(&client, &cfg, &ch, &ectx, Some(&cancel)).await
                {
                    total_items += items.len();
                    done += 1;
                    let avg = started.elapsed().as_secs_f64() / (done.max(1) as f64);
                    let eta_secs = ((total.saturating_sub(done)) as f64 * avg).round() as u64;
                    let _ = tx.send(WorkshopEvent::BatchChapterDone {
                        chapter_idx: ch.idx,
                        done,
                        total,
                        eta_secs,
                        items,
                    });
                    ctx_c.request_repaint();
                } else {
                    done += 1;
                }
            }
            let _ = tx.send(WorkshopEvent::BatchAllDone { total, total_items });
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
            state.busy_label = format!("正在抽取第 {ch_idx} 章...");
            rt.spawn(async move {
                let ectx = ExtractionContext {
                    target_lang: &t_lang,
                    source_lang: &s_lang,
                    doc_kind,
                    custom_prompt: Some(&resolved_prompt),
                };
                match extract_chapter_knowledge(&client, &cfg, &ch, &ectx, Some(&cancel)).await {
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

    // Extraction quality diagnostics & targeted re-extraction
    if eq.missing_translation > 0 || eq.duplicate_terms > 0 || !eq.course_collisions.is_empty() {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(
                    WARN_AMBER,
                    format!(
                        "⚠ 抽取质检：缺释义 {} · 重复词 {} · 与当前课程释义冲突 {}",
                        eq.missing_translation,
                        eq.duplicate_terms,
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
    if !proj.chapters.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.weak("定向补抽首章:");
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
    ui.separator();

    ui.columns(2, |cols| {
        ScrollArea::vertical()
            .id_salt("knowledge_review_scroll")
            .show(&mut cols[0], |ui| {
                let mut rm_idx = None;
                for (i, item) in proj.knowledge.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut item.selected, "");
                        ui.colored_label(BRAND_TEAL, format!("[{}]", item.kind));
                        ui.add(TextEdit::singleline(&mut item.term).desired_width(130.0));
                        ui.add(TextEdit::singleline(&mut item.translation).desired_width(130.0));
                        if ui.small_button("🗑").clicked() {
                            rm_idx = Some(i);
                        }
                    });
                }
                if let Some(i) = rm_idx {
                    proj.knowledge.remove(i);
                }
            });

        cols[1].label(
            RichText::new(format!(
                "🫧 已勾选气泡池 (词 {} · 表达 {} · 语法 {})",
                pool_counts.vocab, pool_counts.expressions, pool_counts.grammar
            ))
            .strong()
            .color(BRAND_TEAL),
        );
        ScrollArea::vertical()
            .id_salt("knowledge_bubble_scroll")
            .show(&mut cols[1], |ui| {
                ui.horizontal_wrapped(|ui| {
                    for item in proj.knowledge.iter().filter(|k| k.selected).take(200) {
                        ui.label(
                            RichText::new(format!(" {} · {} ", item.term, item.translation))
                                .small()
                                .color(Color32::WHITE)
                                .background_color(BRAND_TEAL),
                        );
                    }
                });
            });
    });

    if let Some(kind) = targeted_reextract {
        if let Some(ch) = proj.chapters.first().cloned() {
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
            state.busy_label = format!("定向补抽 [{kind}] 中...");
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
    state: &mut WorkshopState,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
) {
    let Some(proj) = &mut state.active_project else {
        return;
    };
    let genre_label = proj
        .profile
        .as_ref()
        .map(|p| p.kind.label())
        .unwrap_or("教材");
    let pool_counts = count_pool_kinds(&proj.grounded_pool_json());

    // Parameter band + PromptTemplateBar + Bubble Pool Popover trigger
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("主题:");
            ui.add(TextEdit::singleline(&mut state.topic).desired_width(165.0));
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
                .small_button(format!("🫧 气泡池＋ ({})", pool_counts.total))
                .clicked()
            {
                state.bubble_popover_open = !state.bubble_popover_open;
            }
            if ui
                .add_enabled(!state.busy, egui::Button::new("🚀 生成章节草稿"))
                .clicked()
            {
                if !state.extra_prompt.trim().is_empty() {
                    state.prompt_library.push_history(&state.extra_prompt);
                    let _ = state.prompt_library.save(&state.prompt_lib_path);
                }
                let interpolated_prompt =
                    PromptLibrary::interpolate(&state.extra_prompt, genre_label);
                let req = DraftGenerationRequest {
                    topic: state.topic.clone(),
                    level: state.level.clone(),
                    unit_count: state.unit_count,
                    lessons_per_unit: state.lessons_per_unit,
                    template: state.template.clone(),
                    mode: state.mode,
                    extra_prompt: interpolated_prompt,
                    target_lang: proj.target_lang.clone(),
                    grounded_pool: proj.grounded_pool_json(),
                    chat_context: proj.chat_history.clone(),
                    skip_fix: state.skip_fix,
                    skip_explain: state.skip_explain,
                };
                state.cancel_flag.store(false, Ordering::Relaxed);
                let cancel = Arc::clone(&state.cancel_flag);
                let client = Arc::clone(ai_client);
                let cfg = ai_cfg.clone();
                let tx = state.tx.clone();
                let ctx_c = ctx.clone();
                let (ptx, prx) = mpsc::channel();
                // Bridge pipeline step progress to WorkshopEvent in a light relay thread
                let tx_prog = tx.clone();
                let ctx_prog = ctx.clone();
                std::thread::spawn(move || {
                    while let Ok(steps) = prx.recv() {
                        let _ = tx_prog.send(WorkshopEvent::PipelineProgress(steps));
                        ctx_prog.request_repaint();
                    }
                });
                state.busy = true;
                state.busy_label = "正在运行 7 步 AI 生成流水线...".to_string();
                rt.spawn(async move {
                    match run_generation_pipeline_with_progress(
                        &client,
                        &cfg,
                        &req,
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
                        Err(e) => {
                            let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                        }
                    }
                    ctx_c.request_repaint();
                });
            }
        });

        // PromptTemplateBar (`[genre]` + saved templates + 20-entry history)
        ui.horizontal_wrapped(|ui| {
            ui.label("Prompt 模板:");
            ComboBox::from_id_salt("workshop_prompt_tpls")
                .selected_text("选择预设模板...")
                .width(150.0)
                .show_ui(ui, |ui| {
                    for t in &state.prompt_library.templates {
                        if ui.selectable_label(false, format!("[{}] {}", t.genre, t.name)).clicked() {
                            state.extra_prompt = PromptLibrary::interpolate(&t.text, genre_label);
                        }
                    }
                });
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
            ui.label("额外要求 (支持 [genre]):");
            ui.add(
                TextEdit::singleline(&mut state.extra_prompt)
                    .hint_text("例如：突出元音和谐、多加听音选词和情景对话...")
                    .desired_width(f32::INFINITY),
            );
        });
    });

    // Bubble Pool Popover window
    if state.bubble_popover_open {
        let mut pop_open = state.bubble_popover_open;
        egui::Window::new(format!("🫧 Grounded 气泡池 ({} 项)", pool_counts.total))
            .open(&mut pop_open)
            .default_size([420.0, 260.0])
            .show(ctx, |ui| {
                ui.weak(format!(
                    "词汇 {} · 表达 {} · 语法 {}（生成草稿时自动作为 Grounded Pool 注入）",
                    pool_counts.vocab, pool_counts.expressions, pool_counts.grammar
                ));
                ui.separator();
                ScrollArea::vertical().show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for item in proj.knowledge.iter().filter(|k| k.selected).take(150) {
                            ui.label(
                                RichText::new(format!(" {} · {} ", item.term, item.translation))
                                    .small()
                                    .color(Color32::WHITE)
                                    .background_color(BRAND_TEAL),
                            );
                        }
                    });
                });
            });
        state.bubble_popover_open = pop_open;
    }

    // Real-time 7-step Pipeline progress bar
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

    ui.separator();

    // Streaming chat area + Expand button
    ui.horizontal(|ui| {
        ui.weak("AI 教研共创对话（支持附带图片/文档，对话共识自动注入草稿生成）：");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("⛶ 放大对话").clicked() {
                state.chat_expanded = true;
            }
        });
    });

    let p = crate::theme::palette(ui.ctx());
    ScrollArea::vertical()
        .max_height(230.0)
        .id_salt("workshop_chat_scroll")
        .show(ui, |ui| {
            render_chat_messages(ui, &proj.chat_history, &state.streaming_reply, &p);
        });

    // ChatExpand full modal
    if state.chat_expanded {
        let mut exp_open = state.chat_expanded;
        egui::Window::new("💬 教研共创对话（全屏视图）")
            .open(&mut exp_open)
            .default_size([760.0, 560.0])
            .resizable(true)
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .id_salt("workshop_chat_expanded_scroll")
                    .show(ui, |ui| {
                        render_chat_messages(ui, &proj.chat_history, &state.streaming_reply, &p);
                    });
            });
        state.chat_expanded = exp_open;
    }

    // AttachmentBar (images -> base64 multimodal, PDF/DOCX/TXT -> extracted text)
    ui.horizontal_wrapped(|ui| {
        if ui.small_button("📎 添加图片/文档附件").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("图片或文档", &["png", "jpg", "jpeg", "webp", "pdf", "docx", "md", "txt"])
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
                if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
                    if let Ok(bytes) = std::fs::read(&path) {
                        let mime = match ext.as_str() {
                            "jpg" | "jpeg" => "image/jpeg",
                            "webp" => "image/webp",
                            _ => "image/png",
                        };
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                        state.attachments.push(WorkshopAttachment {
                            name,
                            is_image: true,
                            data_url_or_text: format!("data:{mime};base64,{b64}"),
                        });
                    }
                } else if let Ok(txt) = load_source_text(&path) {
                    let excerpt: String = txt.chars().take(4000).collect();
                    state.attachments.push(WorkshopAttachment {
                        name,
                        is_image: false,
                        data_url_or_text: excerpt,
                    });
                }
            }
        }
        let mut rm_att = None;
        for (i, att) in state.attachments.iter().enumerate() {
            let icon = if att.is_image { "🖼" } else { "📄" };
            if ui.small_button(format!("{icon} {} ✕", att.name)).clicked() {
                rm_att = Some(i);
            }
        }
        if let Some(i) = rm_att {
            state.attachments.remove(i);
        }
    });

    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let send_clicked = ui
                .add_enabled(
                    !state.busy
                        && (!state.chat_input.trim().is_empty() || !state.attachments.is_empty()),
                    egui::Button::new("发送"),
                )
                .clicked();
            ui.add(
                TextEdit::singleline(&mut state.chat_input)
                    .hint_text("和 AI 对话讨论教学设计、例句、粘贴教材图片或文档...")
                    .desired_width(f32::INFINITY),
            );
            if send_clicked {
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
                proj.chat_history.push(ChatMessage::user(text.clone()));
                let mut msgs = vec![ChatMessage::system(&sys_prompt)];
                msgs.extend(proj.chat_history.clone());

                let client = Arc::clone(ai_client);
                let cfg = ai_cfg.clone();
                let tx = state.tx.clone();
                let ctx_c = ctx.clone();
                state.cancel_flag.store(false, Ordering::Relaxed);
                let cancel = Arc::clone(&state.cancel_flag);
                state.busy = true;
                state.busy_label = if image_urls.is_empty() {
                    "AI 回复中...".to_string()
                } else {
                    "AI 多模态识图回复中...".to_string()
                };
                rt.spawn(async move {
                    let res = if !image_urls.is_empty() {
                        match client
                            .chat_multimodal(&cfg, &sys_prompt, &text, &image_urls, Some(&cancel))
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
        });
    });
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
) -> Option<SelectedNode> {
    let Some(proj) = &state.active_project else {
        return None;
    };
    let Some(draft_val) = proj.draft_section_json.clone() else {
        ui.weak("尚未生成草稿，请先在「③ 草稿」阶段生成章节 JSON。");
        return None;
    };
    let pool_json = proj.grounded_pool_json();
    let target_lang = proj.target_lang.clone();
    let has_prev_draft = proj.previous_draft_json.is_some();

    let mut jump = None;
    let mut trigger_regen_unit: Option<(Section, String)> = None;
    let mut trigger_regen_lesson: Option<(Section, String, String)> = None;
    let mut trigger_ai_fix_val: Option<Section> = None;
    let mut trigger_ai_fix_quality: Option<(Section, String)> = None;
    let mut do_restore_prev = false;

    // Stage 4 action toolbar
    if let Ok(sec) = parse_section_draft(&draft_val) {
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("🌐 网页预览草稿").clicked() {
                let html = turna_media::render_section_preview_html_with_vocab(
                    &sec,
                    &target_lang,
                    &store.bundle.vocab,
                    false,
                );
                let out_path = std::env::temp_dir().join(format!("turna_draft_{}.html", sec.id));
                if std::fs::write(&out_path, html).is_ok() {
                    let uri = format!("file:///{}", out_path.to_string_lossy().replace('\\', "/"));
                    ctx.open_url(egui::OpenUrl::new_tab(uri));
                }
            }
            if ui.small_button("🔍 对比同 ID 现有章节").clicked() {
                if let Some(existing) = store.bundle.sections.iter().find(|s| s.id == sec.id) {
                    let rep = turna_course_core::diff_sections(existing, &sec);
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
                    state.draft_diff_modal =
                        Some(format!("当前课程中尚无同 ID 章节 `{}`，将作为全新章节导入。", sec.id));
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
            if has_prev_draft && ui.small_button("↩ 恢复上一版草稿").clicked() {
                do_restore_prev = true;
            }
        });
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
                        "Grounded 覆盖率：{}/{} ({:.0}%) · 新词标签 {}",
                        cov.covered_count,
                        cov.pool_total,
                        cov.coverage_ratio * 100.0,
                        cov.new_tag_count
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

                // 6-dimension drilldown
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
                    .max_height(240.0)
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

        // Right: ImportTargetDialog (Section merge vs Append lessons into chosen Unit + resource merge)
        cols[1].label(RichText::new("🔀 幂等合并目标与导入").strong().color(BRAND_TEAL));
        cols[1].checkbox(
            &mut state.import_into_unit_mode,
            "仅提取草稿课时追加到指定现有 Unit（不新建 Section）",
        );

        if state.import_into_unit_mode && store.is_loaded() {
            if state.target_section_id.is_empty() {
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
        } else {
            cols[1].radio_value(
                &mut state.import_strategy,
                ImportStrategy::AppendAsNew,
                "作为新 Section 追加（冲突 ID 自动改写）",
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
            if state.import_into_unit_mode {
                let lesson_cnt: usize = sec.units.iter().map(|u| u.lessons.len()).sum();
                cols[1].label(format!(
                    "将提取草稿中的 {lesson_cnt} 节课时并追加至 `{}` / `{}`，并自动合并内嵌词汇/表达/语法。",
                    state.target_section_id,
                    state.target_unit_id
                ));
                cols[1].add_space(8.0);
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
                        state.import_strategy == ImportStrategy::MergeOverwriteExisting,
                    );
                    state.status_notice = Some((
                        format!(
                            "已导入 +{added}/覆{replaced} 节课时到 `{}`，并合入资源（词+{v_add} 表达+{e_add} 语法+{g_add}）",
                            state.target_unit_id
                        ),
                        false,
                    ));
                    jump = Some(SelectedNode::Unit {
                        section_id: state.target_section_id.clone(),
                        unit_id: state.target_unit_id.clone(),
                    });
                }
            } else {
                let preview = preview_section_merge(&store.bundle, &sec, state.import_strategy);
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
                cols[1].add_space(10.0);
                if cols[1]
                    .button("✅ 确认导入到当前课程并合并内嵌资源 (支持 Ctrl+Z 撤销)")
                    .clicked()
                {
                    let (v_add, e_add, g_add) =
                        merge_section_resources_into_bundle(&mut store.bundle, &mut sec);
                    let (sid, _) = apply_section_merge(store, sec, state.import_strategy);
                    state.status_notice = Some((
                        format!(
                            "已导入章节 `{sid}` 并合入资源（词+{v_add} 表达+{e_add} 语法+{g_add}），请 Ctrl+S 保存并通过校验。"
                        ),
                        false,
                    ));
                    jump = Some(SelectedNode::Section(sid));
                }
            }
        }
    });

    // Dispatch async Stage 4 operations cleanly outside `active_project` immutable borrow
    if do_restore_prev {
        if let Some(proj) = &mut state.active_project {
            if proj.restore_previous_draft() {
                let _ = proj.save_to_dir(&state.projects_root);
                state.status_notice = Some(("已恢复上一版草稿".to_string(), false));
            }
        }
    } else if let Some((sec, uid)) = trigger_regen_unit {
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
            match regenerate_unit_in_section(&client, &cfg, &sec, &uid, &instr, &target_lang, Some(&cancel)).await {
                Ok(updated) => {
                    if let Ok(v) = serde_json::to_value(&updated) {
                        let _ = tx.send(WorkshopEvent::DraftUpdated {
                            section_json: v,
                            notice: format!("已完成单元 `{uid}` 局部重生（可一键恢复上一版）"),
                        });
                    }
                }
                Err(e) => {
                    let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                }
            }
            ctx_c.request_repaint();
        });
    } else if let Some((sec, uid, lid)) = trigger_regen_lesson {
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
            match regenerate_lesson_in_section(&client, &cfg, &sec, &uid, &lid, &instr, &target_lang, Some(&cancel)).await {
                Ok(updated) => {
                    if let Ok(v) = serde_json::to_value(&updated) {
                        let _ = tx.send(WorkshopEvent::DraftUpdated {
                            section_json: v,
                            notice: format!("已完成课时 `{lid}` 局部重生（可一键恢复上一版）"),
                        });
                    }
                }
                Err(e) => {
                    let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                }
            }
            ctx_c.request_repaint();
        });
    } else if let Some(sec) = trigger_ai_fix_val {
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
                match ai_fix_section_problems(&client, &cfg, &sec, &probs, &target_lang, Some(&cancel)).await {
                    Ok(fixed) => {
                        if let Ok(v) = serde_json::to_value(&fixed) {
                            let _ = tx.send(WorkshopEvent::DraftUpdated {
                                section_json: v,
                                notice: "AI 校验错误修复完成".to_string(),
                            });
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                    }
                }
                ctx_c.request_repaint();
            });
        }
    } else if let Some((sec, hints)) = trigger_ai_fix_quality {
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
                    if let Ok(v) = serde_json::to_value(&fixed) {
                        let _ = tx.send(WorkshopEvent::DraftUpdated {
                            section_json: v,
                            notice: "AI 质量定向精修完成".to_string(),
                        });
                    }
                }
                Err(e) => {
                    let _ = tx.send(WorkshopEvent::Error(e.to_string()));
                }
            }
            ctx_c.request_repaint();
        });
    }

    jump
}
