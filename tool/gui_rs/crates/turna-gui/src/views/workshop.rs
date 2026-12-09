//! AI Course Workshop: Project Library <-> 4-Stage Canvas (Materials / Knowledge / Draft / Import).
//!
//! Mirrors `tool/gui/src/dialogs/workshop_window.py` & `widgets/workshop_canvas.py`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use egui::{Color32, Context, RichText, ScrollArea, TextEdit, Ui};
use serde_json::Value;
use tokio::runtime::Runtime;
use turna_ai::{
    extract_chapter_knowledge, load_source_text, profile_document, run_generation_pipeline,
    score_section_quality, split_chapters_auto, AiClient, AiConfig, ChatMessage, DocumentKind,
    DraftGenerationRequest, GenerationMode, KnowledgeItem, ModelRole, PipelineStep, QualityReport,
    StepStatus, TextbookProject, WorkshopStage,
};
use turna_course_core::{
    apply_section_merge, parse_section_draft, preview_section_merge, CourseStore, ImportStrategy,
};

use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::views::SelectedNode;

pub enum WorkshopEvent {
    ChapterExtracted {
        chapter_idx: usize,
        items: Vec<KnowledgeItem>,
        cascaded: bool,
    },
    PipelineFinished {
        steps: Vec<PipelineStep>,
        section_json: Value,
        quality: Option<QualityReport>,
        explanation: String,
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
    // Chat input
    pub chat_input: String,
    pub streaming_reply: String,
    // Pipeline & Import state
    pub pipeline_steps: Vec<PipelineStep>,
    pub last_quality: Option<QualityReport>,
    pub last_explanation: String,
    pub import_strategy: ImportStrategy,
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
        Self {
            projects_root,
            projects,
            active_project: None,
            new_project_name: "新 AI 课程项目".to_string(),
            new_project_lang: "tr".to_string(),
            topic: "咖啡馆点单与问候".to_string(),
            level: "A1".to_string(),
            unit_count: 1,
            lessons_per_unit: 3,
            template: "intro".to_string(),
            mode: GenerationMode::Fast,
            extra_prompt: String::new(),
            skip_fix: false,
            skip_explain: false,
            chat_input: String::new(),
            streaming_reply: String::new(),
            pipeline_steps: Vec::new(),
            last_quality: None,
            last_explanation: String::new(),
            import_strategy: ImportStrategy::AppendAsNew,
            busy: false,
            busy_label: String::new(),
            status_notice: None,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            rx,
            tx,
        }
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
                    let extra = if cascaded { "（已自动降级为仅词汇抽取）" } else { "" };
                    self.status_notice = Some((
                        format!("第 {chapter_idx} 章抽取完成：共 {count} 条知识点{extra}"),
                        false,
                    ));
                }
                WorkshopEvent::PipelineFinished {
                    steps,
                    section_json,
                    quality,
                    explanation,
                } => {
                    self.busy = false;
                    self.pipeline_steps = steps;
                    self.last_quality = quality;
                    self.last_explanation = explanation;
                    if let Some(proj) = &mut self.active_project {
                        proj.draft_section_json = Some(section_json);
                        proj.stage = WorkshopStage::Import;
                        let _ = proj.save_to_dir(&self.projects_root);
                    }
                    self.status_notice =
                        Some(("草稿生成完成，已切换至「导入」阶段审阅".to_string(), false));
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
pub fn show_workshop_view(
    ctx: &Context,
    ui: &mut Ui,
    store: &mut CourseStore,
    state: &mut WorkshopState,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
) -> Option<SelectedNode> {
    state.poll_events();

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
                (WorkshopStage::Import, "④ 导入"),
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

    let stage = match &state.active_project {
        Some(p) => p.stage,
        None => return None,
    };

    match stage {
        WorkshopStage::Materials => {
            show_materials_stage(ctx, ui, state, ai_client, ai_cfg, rt);
        }
        WorkshopStage::Knowledge => {
            show_knowledge_stage(ui, state);
        }
        WorkshopStage::Draft => {
            show_draft_stage(ctx, ui, state, ai_client, ai_cfg, rt);
        }
        WorkshopStage::Import => {
            jump = show_import_stage(ui, store, state);
        }
    }

    // Footer bar: model / cache / token usage
    ui.separator();
    ui.horizontal(|ui| {
        let usage = ai_client.usage.snapshot();
        let cache = ai_client.cache.stats();
        ui.weak(format!(
            "JSON: {} · Chat: {} · 缓存命中 {}/{} · Tokens: {} (~${:.4})",
            ai_cfg.model_for(ModelRole::Json),
            ai_cfg.model_for(ModelRole::Chat),
            cache.hits,
            cache.hits + cache.misses,
            usage.total_tokens,
            usage.estimated_cost_usd
        ));
    });

    jump
}

fn show_project_library(ui: &mut Ui, state: &mut WorkshopState) {
    ui.heading("✨ 课程工坊 · 项目库");
    ui.weak("双轨道 AI 创作：支持「教材项目（切章抽取 → Grounded 生成）」与「空白 AI 项目」。");
    ui.separator();

    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label("项目名:");
            ui.add(TextEdit::singleline(&mut state.new_project_name).desired_width(220.0));
            ui.label("目标语言:");
            ui.add(TextEdit::singleline(&mut state.new_project_lang).desired_width(60.0));
            if ui.button("✨ 新建空白 AI 项目").clicked() {
                let proj = TextbookProject::new_blank(
                    state.new_project_name.clone(),
                    state.new_project_lang.clone(),
                );
                let _ = proj.save_to_dir(&state.projects_root);
                state.active_project = Some(proj);
                state.projects = TextbookProject::load_all(&state.projects_root);
            }
            if ui.button("📖 从教材新建...").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("教材文档", &["md", "txt", "docx"])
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
                            "({}) · {} 章 · {} 知识点",
                            p.target_lang,
                            p.chapters.len(),
                            p.knowledge.len()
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
                state.active_project = Some(state.projects[idx].clone());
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

fn show_materials_stage(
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

    ui.horizontal(|ui| {
        if ui.button("📂 载入/替换教材 (.md / .txt / .docx)").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("教材文档", &["md", "txt", "docx"])
                .pick_file()
            {
                if let Ok(text) = load_source_text(&path) {
                    proj.profile = Some(profile_document(&text));
                    proj.chapters = split_chapters_auto(&text);
                    proj.source_file = Some(path.display().to_string());
                    let _ = proj.save_to_dir(&state.projects_root);
                }
            }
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

    if let Some(ch_idx) = trigger_extract {
        if let Some(ch) = proj.chapters.iter().find(|c| c.idx == ch_idx).cloned() {
            let client = Arc::clone(ai_client);
            let cfg = ai_cfg.clone();
            let tx = state.tx.clone();
            let ctx_c = ctx.clone();
            let t_lang = proj.target_lang.clone();
            let s_lang = proj.source_lang.clone();
            let doc_kind = proj
                .profile
                .as_ref()
                .map(|p| p.kind)
                .unwrap_or(DocumentKind::Textbook);
            state.cancel_flag.store(false, Ordering::Relaxed);
            let cancel = Arc::clone(&state.cancel_flag);
            state.busy = true;
            state.busy_label = format!("正在抽取第 {ch_idx} 章...");
            rt.spawn(async move {
                match extract_chapter_knowledge(
                    &client,
                    &cfg,
                    &ch,
                    &t_lang,
                    &s_lang,
                    doc_kind,
                    None,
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

fn show_knowledge_stage(ui: &mut Ui, state: &mut WorkshopState) {
    let Some(proj) = &mut state.active_project else {
        return;
    };
    let selected_cnt = proj.knowledge.iter().filter(|k| k.selected).count();

    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("知识点审校 ({} 条 · 已勾选 {})", proj.knowledge.len(), selected_cnt)).strong());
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

        cols[1].label(RichText::new("🫧 已勾选气泡池 (Grounded Pool)").strong().color(BRAND_TEAL));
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

    // Parameter band
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("主题:");
            ui.add(TextEdit::singleline(&mut state.topic).desired_width(180.0));
            ui.label("等级:");
            ui.add(TextEdit::singleline(&mut state.level).desired_width(50.0));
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
            egui::ComboBox::from_id_salt("workshop_tpl_combo")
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
            ui.selectable_value(&mut state.mode, GenerationMode::Refine, "🔬 精修流水线");
            if state.mode == GenerationMode::Refine {
                ui.checkbox(&mut state.skip_fix, "跳过修复");
                ui.checkbox(&mut state.skip_explain, "跳过解释");
            }
            if ui
                .add_enabled(!state.busy, egui::Button::new("🚀 生成章节草稿"))
                .clicked()
            {
                let req = DraftGenerationRequest {
                    topic: state.topic.clone(),
                    level: state.level.clone(),
                    unit_count: state.unit_count,
                    lessons_per_unit: state.lessons_per_unit,
                    template: state.template.clone(),
                    mode: state.mode,
                    extra_prompt: state.extra_prompt.clone(),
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
                state.busy = true;
                state.busy_label = "正在运行 AI 课程生成流水线...".to_string();
                rt.spawn(async move {
                    match run_generation_pipeline(&client, &cfg, &req, Some(&cancel)).await {
                        Ok(res) => {
                            let _ = tx.send(WorkshopEvent::PipelineFinished {
                                steps: res.steps,
                                section_json: res.section_json,
                                quality: res.quality,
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
        ui.horizontal(|ui| {
            ui.label("AI 悄悄话 / 额外要求:");
            ui.add(
                TextEdit::singleline(&mut state.extra_prompt)
                    .hint_text("例如：突出元音和谐、多加听音选词和情景对话...")
                    .desired_width(f32::INFINITY),
            );
        });
    });

    // Pipeline steps checklist (when available)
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

    // Streaming chat area (styled message bubbles)
    let p = crate::theme::palette(ui.ctx());
    ScrollArea::vertical()
        .max_height(280.0)
        .id_salt("workshop_chat_scroll")
        .show(ui, |ui| {
            for m in &proj.chat_history {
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
                                .color(if is_user { p.accent_text } else { p.text_secondary }),
                        );
                        ui.label(&m.content);
                    });
                ui.add_space(6.0);
            }
            if !state.streaming_reply.is_empty() {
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
                        ui.label(&state.streaming_reply);
                    });
            }
        });

    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let send_clicked = ui
                .add_enabled(
                    !state.busy && !state.chat_input.trim().is_empty(),
                    egui::Button::new("发送"),
                )
                .clicked();
            ui.add(
                TextEdit::singleline(&mut state.chat_input)
                    .hint_text("和 AI 对话讨论教学设计、例句或题型安排...")
                    .desired_width(f32::INFINITY),
            );
            if send_clicked {
                let text = std::mem::take(&mut state.chat_input);
                proj.chat_history.push(ChatMessage::user(text));
                let mut msgs = vec![ChatMessage::system(format!(
                    "你是 Turna 教研助手，正在与老师共同设计「{}」（语言：{}，CEFR：{}）章节课程。回答简洁具体，聚焦教学目标、例句与题型编排。",
                    state.topic, proj.target_lang, state.level
                ))];
                msgs.extend(proj.chat_history.clone());
                let client = Arc::clone(ai_client);
                let cfg = ai_cfg.clone();
                let tx = state.tx.clone();
                let ctx_c = ctx.clone();
                state.cancel_flag.store(false, Ordering::Relaxed);
                let cancel = Arc::clone(&state.cancel_flag);
                state.busy = true;
                state.busy_label = "AI 回复中...".to_string();
                rt.spawn(async move {
                    let tx_delta = tx.clone();
                    let ctx_delta = ctx_c.clone();
                    let res = client
                        .chat_stream(&cfg, ModelRole::Chat, &msgs, Some(&cancel), |chunk| {
                            let _ = tx_delta.send(WorkshopEvent::ChatDelta(chunk.to_string()));
                            ctx_delta.request_repaint();
                        })
                        .await;
                    match res {
                        Ok(_) => {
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

fn show_import_stage(
    ui: &mut Ui,
    store: &mut CourseStore,
    state: &mut WorkshopState,
) -> Option<SelectedNode> {
    let Some(proj) = &state.active_project else {
        return None;
    };
    let Some(draft_val) = &proj.draft_section_json else {
        ui.weak("尚未生成草稿，请先在「③ 草稿」阶段生成章节 JSON。");
        return None;
    };

    let mut jump = None;

    ui.columns(2, |cols| {
        // Left: draft outline + quality summary
        cols[0].label(RichText::new("📋 结构大纲与质量审阅").strong().color(BRAND_TEAL));
        if !state.last_explanation.is_empty() {
            cols[0].label(&state.last_explanation);
            cols[0].separator();
        }
        match parse_section_draft(draft_val) {
            Ok(sec) => {
                let q = score_section_quality(&sec);
                cols[0].colored_label(
                    if q.mean >= 0.7 { SUCCESS_GREEN } else { WARN_AMBER },
                    format!(
                        "质量分：{:.0}% · {} 课（空课 {}）· {} 种题型",
                        q.mean * 100.0,
                        q.lesson_count,
                        q.empty_lessons,
                        q.unique_interaction_types
                    ),
                );
                for note in &q.notes {
                    cols[0].colored_label(WARN_AMBER, format!("• {note}"));
                }
                cols[0].separator();
                ScrollArea::vertical()
                    .max_height(260.0)
                    .id_salt("draft_outline_scroll")
                    .show(&mut cols[0], |ui| {
                        ui.strong(format!("📂 {} ({})", sec.name, sec.id));
                        for u in &sec.units {
                            ui.label(format!("  📁 {} ({} 课)", u.name, u.lessons.len()));
                            for l in &u.lessons {
                                ui.weak(format!(
                                    "      📄 {} [{}] ({} 题)",
                                    l.name,
                                    l.template_type().label(),
                                    l.item_count()
                                ));
                            }
                        }
                    });
            }
            Err(e) => {
                cols[0].colored_label(DANGER_RED, format!("草稿 JSON 结构异常：{e}"));
            }
        }

        // Right: idempotent merge preview & import button
        cols[1].label(RichText::new("🔀 幂等合并预览与导入").strong().color(BRAND_TEAL));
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
        cols[1].separator();

        if !store.is_loaded() {
            cols[1].colored_label(WARN_AMBER, "请先在主窗口打开或新建一个课程目录，再执行导入。");
        } else if let Ok(sec) = parse_section_draft(draft_val) {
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
            if cols[1].button("✅ 确认导入到当前课程 (支持 Ctrl+Z 撤销)").clicked() {
                let (sid, _) = apply_section_merge(store, sec, state.import_strategy);
                state.status_notice = Some((
                    format!("已导入章节 `{sid}`！请记得在主窗口按 Ctrl+S 保存并通过校验。"),
                    false,
                ));
                jump = Some(SelectedNode::Section(sid));
            }
        }
    });

    jump
}
