//! Whole-Course Planning modal window:
//! - Saved plans switcher & delete (`CoursePlanStore`)
//! - Real LLM whole-course outline + global_vocab + spiral vocabulary generation (`ai_generate_course_plan`)
//! - Heuristic syllabus document import
//! - 3 sub-tabs: Sections Outline, Global Lexicon, Plan JSON
//! - Single-section & sequential batch generation of all pending sections with cancel & strategy selection
//!
//! Mirrors `tool/gui/src/widgets/course_plan_window.py`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use egui::{ComboBox, Context, RichText, ScrollArea, TextEdit};
use serde_json::{json, Value};
use tokio::runtime::Runtime;
use turna_ai::{
    ai_generate_course_plan, assign_deterministic_plan_ids, load_source_text,
    parse_syllabus_heuristic, run_generation_pipeline, validate_course_plan, AiClient, AiConfig,
    CoursePlan, CoursePlanParams, CoursePlanStore, DraftGenerationRequest, GenerationMode,
};
use turna_course_core::{apply_section_merge, parse_section_draft, CourseStore, ImportStrategy};

use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::views::SelectedNode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PlanTab {
    #[default]
    Outline,
    Lexicon,
    Json,
}

enum PlanEvent {
    FullPlanReady(CoursePlan),
    SectionDraftReady { section_id: String, draft: Value },
    BatchProgress(String),
    BatchFinished(usize, usize),
    Error(String),
}

pub struct CoursePlanWindowState {
    pub open: bool,
    pub store_root: PathBuf,
    pub saved_plans: Vec<CoursePlan>,
    pub current: CoursePlan,
    pub syllabus_hint: String,
    tab: PlanTab,
    pub import_strategy: ImportStrategy,
    pub gen_mode: GenerationMode,
    pub busy: bool,
    pub cancel_flag: Arc<AtomicBool>,
    pub notice: Option<(String, bool)>,
    rx: mpsc::Receiver<PlanEvent>,
    tx: mpsc::Sender<PlanEvent>,
}

impl CoursePlanWindowState {
    pub fn new(store_root: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        let ps = CoursePlanStore::new(&store_root);
        let saved_plans = ps.list_plans();
        let current = saved_plans
            .first()
            .cloned()
            .unwrap_or_else(|| parse_syllabus_heuristic("", &CoursePlanParams::default()));
        Self {
            open: false,
            store_root,
            saved_plans,
            current,
            syllabus_hint: String::new(),
            tab: PlanTab::Outline,
            import_strategy: ImportStrategy::AppendAsNew,
            gen_mode: GenerationMode::Refine,
            busy: false,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            notice: None,
            rx,
            tx,
        }
    }

    fn poll(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                PlanEvent::FullPlanReady(plan) => {
                    self.busy = false;
                    let ps = CoursePlanStore::new(&self.store_root);
                    let _ = ps.save_plan(&plan);
                    self.current = plan;
                    self.saved_plans = ps.list_plans();
                    self.notice = Some((
                        format!(
                            "✨ AI 已生成整门课程大纲：{} 章，全局词表 {} 词",
                            self.current.sections.len(),
                            self.current.global_vocab.len()
                        ),
                        false,
                    ));
                }
                PlanEvent::SectionDraftReady { section_id, draft } => {
                    let ps = CoursePlanStore::new(&self.store_root);
                    let _ = ps.save_section_draft(&self.current.id, &section_id, &draft);
                    if let Some(sec) = self
                        .current
                        .sections
                        .iter_mut()
                        .find(|s| s.id == section_id)
                    {
                        sec.generated = true;
                    }
                    let _ = ps.save_plan(&self.current);
                    self.notice = Some((
                        format!("章节 {section_id} 草稿已保存至 drafts/，可点击「导入本节」"),
                        false,
                    ));
                }
                PlanEvent::BatchProgress(msg) => {
                    self.notice = Some((msg, false));
                }
                PlanEvent::BatchFinished(ok, fail) => {
                    self.busy = false;
                    self.notice = Some((
                        format!("批量生成结束：成功 {ok} 章，失败 {fail} 章"),
                        fail > 0,
                    ));
                }
                PlanEvent::Error(e) => {
                    self.busy = false;
                    self.notice = Some((format!("生成失败: {e}"), true));
                }
            }
        }
    }
}

pub fn show_course_plan_window(
    ctx: &Context,
    state: &mut CoursePlanWindowState,
    course_store: &mut CourseStore,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
) -> Option<SelectedNode> {
    if !state.open {
        return None;
    }
    state.poll();
    if state.busy {
        ctx.request_repaint();
    }

    let mut open = state.open;
    let mut jump: Option<SelectedNode> = None;

    egui::Window::new("🗺 整门课程规划 (Course Planner)")
        .open(&mut open)
        .resizable(true)
        .default_size([860.0, 600.0])
        .show(ctx, |ui| {
            // Saved plans bar
            ui.horizontal_wrapped(|ui| {
                ui.label("已保存规划:");
                let mut switch_plan: Option<CoursePlan> = None;
                let mut delete_plan_id: Option<String> = None;
                ComboBox::from_id_salt("saved_plans_combo")
                    .selected_text(format!("{} ({})", state.current.params.title, state.current.id))
                    .width(240.0)
                    .show_ui(ui, |ui| {
                        for p in &state.saved_plans {
                            let sel = p.id == state.current.id;
                            if ui
                                .selectable_label(sel, format!("{} ({} 章)", p.params.title, p.sections.len()))
                                .clicked()
                            {
                                switch_plan = Some(p.clone());
                            }
                        }
                    });
                if let Some(p) = switch_plan {
                    state.current = p;
                }
                if ui.small_button("➕ 新建规划").clicked() {
                    state.current = parse_syllabus_heuristic("", &CoursePlanParams::default());
                    state.syllabus_hint.clear();
                }
                if ui.small_button("💾 保存").clicked() {
                    let ps = CoursePlanStore::new(&state.store_root);
                    if ps.save_plan(&state.current).is_ok() {
                        state.saved_plans = ps.list_plans();
                        state.notice = Some(("已保存当前课程规划".to_string(), false));
                    }
                }
                if ui.small_button("🗑 删除规划").clicked() {
                    delete_plan_id = Some(state.current.id.clone());
                }
                if let Some(pid) = delete_plan_id {
                    let ps = CoursePlanStore::new(&state.store_root);
                    if ps.delete_plan(&pid).is_ok() {
                        state.saved_plans = ps.list_plans();
                        state.current = state
                            .saved_plans
                            .first()
                            .cloned()
                            .unwrap_or_else(|| parse_syllabus_heuristic("", &CoursePlanParams::default()));
                        state.notice = Some((format!("已删除规划 {pid}"), false));
                    }
                }
            });

            ui.separator();

            // Action bar
            ui.horizontal_wrapped(|ui| {
                if ui.button("📄 载入教学纲领...").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("纲领文档", &["md", "txt", "docx"])
                        .pick_file()
                    {
                        match load_source_text(&path) {
                            Ok(text) => {
                                state.syllabus_hint = text.clone();
                                state.current =
                                    parse_syllabus_heuristic(&text, &state.current.params);
                                assign_deterministic_plan_ids(&mut state.current);
                                state.current.warnings = validate_course_plan(&state.current);
                                state.notice = Some((
                                    format!("已启发式解析纲领：共 {} 章（可继续点「AI 生成整门大纲」丰富全局词表）", state.current.sections.len()),
                                    false,
                                ));
                            }
                            Err(e) => state.notice = Some((format!("读取失败: {e}"), true)),
                        }
                    }
                }
                if ui
                    .add_enabled(!state.busy, egui::Button::new("✨ AI 生成整门课程大纲与全局词表"))
                    .clicked()
                {
                    state.busy = true;
                    state.cancel_flag = Arc::new(AtomicBool::new(false));
                    let cancel = state.cancel_flag.clone();
                    let client = ai_client.clone();
                    let cfg = ai_cfg.clone();
                    let params = state.current.params.clone();
                    let hint = state.syllabus_hint.clone();
                    let tx = state.tx.clone();
                    state.notice = Some(("正在调用 AI 生成整门课程大纲与螺旋词汇表...".to_string(), false));
                    rt.spawn(async move {
                        match ai_generate_course_plan(&client, &cfg, params, &hint, Some(&cancel)).await {
                            Ok(plan) => {
                                let _ = tx.send(PlanEvent::FullPlanReady(plan));
                            }
                            Err(e) => {
                                let _ = tx.send(PlanEvent::Error(e.to_string()));
                            }
                        }
                    });
                }

                let pending_secs: Vec<_> = state
                    .current
                    .sections
                    .iter()
                    .filter(|s| !s.generated)
                    .cloned()
                    .collect();
                if ui
                    .add_enabled(
                        !state.busy && !pending_secs.is_empty(),
                        egui::Button::new(format!("🚀 顺序批量生成全部待生成章节 ({})", pending_secs.len())),
                    )
                    .clicked()
                {
                    state.busy = true;
                    state.cancel_flag = Arc::new(AtomicBool::new(false));
                    let cancel = state.cancel_flag.clone();
                    let client = ai_client.clone();
                    let cfg = ai_cfg.clone();
                    let tx = state.tx.clone();
                    let target_lang = state.current.params.target_lang.clone();
                    let global_vocab = state.current.global_vocab.clone();
                    let mode = state.gen_mode;
                    rt.spawn(async move {
                        let total = pending_secs.len();
                        let mut ok = 0usize;
                        let mut fail = 0usize;
                        for (i, sec) in pending_secs.into_iter().enumerate() {
                            if cancel.load(Ordering::Relaxed) {
                                break;
                            }
                            let _ = tx.send(PlanEvent::BatchProgress(format!(
                                "正在批量生成 [{}/{}] {}...",
                                i + 1,
                                total,
                                sec.title
                            )));
                            let vocab_pool: Vec<Value> = global_vocab
                                .iter()
                                .filter(|w| {
                                    sec.new_word_ids.contains(&w.id)
                                        || sec.review_word_ids.contains(&w.id)
                                })
                                .map(|w| json!({"id": w.id, "term": w.term, "translation": w.translation}))
                                .collect();
                            let req = DraftGenerationRequest {
                                topic: sec.title.clone(),
                                level: sec.level.clone(),
                                unit_count: 1,
                                lessons_per_unit: sec.lesson_count.clamp(1, 8),
                                template: "intro".to_string(),
                                mode,
                                extra_prompt: format!("Can-Do: {}", sec.can_do),
                                target_lang: target_lang.clone(),
                                grounded_pool: json!({ "vocab": vocab_pool }),
                                chat_context: Vec::new(),
                                skip_fix: mode == GenerationMode::Fast,
                                skip_explain: true,
                            };
                            match run_generation_pipeline(&client, &cfg, &req, Some(&cancel)).await {
                                Ok(res) => {
                                    ok += 1;
                                    let _ = tx.send(PlanEvent::SectionDraftReady {
                                        section_id: sec.id,
                                        draft: res.section_json,
                                    });
                                }
                                Err(_) => fail += 1,
                            }
                        }
                        let _ = tx.send(PlanEvent::BatchFinished(ok, fail));
                    });
                }

                if state.busy {
                    ui.spinner();
                    if ui.button("⏹ 取消").clicked() {
                        state.cancel_flag.store(true, Ordering::Relaxed);
                    }
                }
            });

            if let Some((msg, is_err)) = &state.notice {
                ui.colored_label(if *is_err { DANGER_RED } else { SUCCESS_GREEN }, msg);
            }

            // Parameters row
            ui.horizontal_wrapped(|ui| {
                ui.label("标题:");
                ui.add(TextEdit::singleline(&mut state.current.params.title).desired_width(160.0));
                ui.label("语言:");
                ui.add(TextEdit::singleline(&mut state.current.params.target_lang).desired_width(48.0));
                ui.label("CEFR:");
                ui.add(TextEdit::singleline(&mut state.current.params.cefr_range).desired_width(64.0));
                ui.label("章数:");
                ui.add(egui::DragValue::new(&mut state.current.params.section_count).range(1..=24));
                ui.label("模式:");
                ui.selectable_value(&mut state.gen_mode, GenerationMode::Fast, "快速");
                ui.selectable_value(&mut state.gen_mode, GenerationMode::Refine, "精修");
                ui.label("导入策略:");
                ComboBox::from_id_salt("plan_import_strategy")
                    .selected_text(match state.import_strategy {
                        ImportStrategy::AppendAsNew => "追加为新章节",
                        ImportStrategy::MergeSkipExisting => "合并（跳过已有）",
                        ImportStrategy::MergeOverwriteExisting => "合并（覆盖已有）",
                    })
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut state.import_strategy, ImportStrategy::AppendAsNew, "追加为新章节");
                        ui.selectable_value(&mut state.import_strategy, ImportStrategy::MergeSkipExisting, "合并（跳过已有）");
                        ui.selectable_value(&mut state.import_strategy, ImportStrategy::MergeOverwriteExisting, "合并（覆盖已有）");
                    });
            });

            ui.separator();
            ui.horizontal(|ui| {
                ui.selectable_value(
                    &mut state.tab,
                    PlanTab::Outline,
                    format!("📋 章节大纲 ({})", state.current.sections.len()),
                );
                ui.selectable_value(
                    &mut state.tab,
                    PlanTab::Lexicon,
                    format!("📚 全局词表 ({})", state.current.global_vocab.len()),
                );
                ui.selectable_value(&mut state.tab, PlanTab::Json, "📝 规划 JSON");
            });
            ui.separator();

            match state.tab {
                PlanTab::Outline => {
                    if !state.current.warnings.is_empty() {
                        for w in &state.current.warnings {
                            ui.colored_label(WARN_AMBER, format!("⚠ {w}"));
                        }
                    }
                    let mut gen_idx: Option<usize> = None;
                    let mut import_sec_id: Option<String> = None;
                    ScrollArea::vertical()
                        .id_salt("course_plan_sections_scroll")
                        .show(ui, |ui| {
                            for (idx, sec) in state.current.sections.iter_mut().enumerate() {
                                egui::Frame::group(ui.style()).show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.colored_label(BRAND_TEAL, RichText::new(format!("#{}", idx + 1)).strong());
                                        ui.monospace(&sec.id);
                                        ui.add(TextEdit::singleline(&mut sec.title).desired_width(220.0));
                                        ui.add(TextEdit::singleline(&mut sec.level).desired_width(48.0));
                                        ui.weak(format!(
                                            "新词 {} · 复习 {}",
                                            sec.new_word_ids.len(),
                                            sec.review_word_ids.len()
                                        ));
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if sec.generated && ui.small_button("📥 导入本节").clicked() {
                                                import_sec_id = Some(sec.id.clone());
                                            }
                                            if ui
                                                .add_enabled(
                                                    !state.busy,
                                                    egui::Button::new(if sec.generated { "🔄 重新生成" } else { "✨ 生成本节" }),
                                                )
                                                .clicked()
                                            {
                                                gen_idx = Some(idx);
                                            }
                                        });
                                    });
                                    ui.horizontal(|ui| {
                                        ui.weak("Can-Do:");
                                        ui.add(TextEdit::singleline(&mut sec.can_do).desired_width(540.0));
                                    });
                                });
                                ui.add_space(4.0);
                            }
                        });

                    if let Some(idx) = gen_idx {
                        let sec = state.current.sections[idx].clone();
                        state.busy = true;
                        state.cancel_flag = Arc::new(AtomicBool::new(false));
                        let cancel = state.cancel_flag.clone();
                        let client = ai_client.clone();
                        let cfg = ai_cfg.clone();
                        let tx = state.tx.clone();
                        let target_lang = state.current.params.target_lang.clone();
                        let mode = state.gen_mode;
                        let vocab_pool: Vec<Value> = state
                            .current
                            .global_vocab
                            .iter()
                            .filter(|w| {
                                sec.new_word_ids.contains(&w.id) || sec.review_word_ids.contains(&w.id)
                            })
                            .map(|w| json!({"id": w.id, "term": w.term, "translation": w.translation}))
                            .collect();
                        let req = DraftGenerationRequest {
                            topic: sec.title.clone(),
                            level: sec.level.clone(),
                            unit_count: 1,
                            lessons_per_unit: sec.lesson_count.clamp(1, 8),
                            template: "intro".to_string(),
                            mode,
                            extra_prompt: format!("Can-Do: {}", sec.can_do),
                            target_lang,
                            grounded_pool: json!({ "vocab": vocab_pool }),
                            chat_context: Vec::new(),
                            skip_fix: mode == GenerationMode::Fast,
                            skip_explain: true,
                        };
                        rt.spawn(async move {
                            match run_generation_pipeline(&client, &cfg, &req, Some(&cancel)).await {
                                Ok(res) => {
                                    let _ = tx.send(PlanEvent::SectionDraftReady {
                                        section_id: sec.id,
                                        draft: res.section_json,
                                    });
                                    let _ = tx.send(PlanEvent::BatchFinished(1, 0));
                                }
                                Err(e) => {
                                    let _ = tx.send(PlanEvent::Error(e.to_string()));
                                }
                            }
                        });
                    }

                    if let Some(sid) = import_sec_id {
                        let ps = CoursePlanStore::new(&state.store_root);
                        if let Some(draft) = ps.load_section_draft(&state.current.id, &sid) {
                            match parse_section_draft(&draft) {
                                Ok(section) => {
                                    let (imported_id, _summary) = apply_section_merge(
                                        course_store,
                                        section,
                                        state.import_strategy,
                                    );
                                    state.notice = Some((
                                        format!("已导入章节 {imported_id}（支持 Ctrl+Z 撤销）"),
                                        false,
                                    ));
                                    jump = Some(SelectedNode::Section(imported_id));
                                }
                                Err(e) => {
                                    state.notice = Some((format!("解析草稿失败: {e}"), true));
                                }
                            }
                        }
                    }
                }
                PlanTab::Lexicon => {
                    if state.current.global_vocab.is_empty() {
                        ui.weak("暂无全局词表，点击上方「✨ AI 生成整门课程大纲与全局词表」自动规划。");
                    } else {
                        ScrollArea::vertical()
                            .id_salt("course_plan_lexicon_scroll")
                            .show(ui, |ui| {
                                egui::Grid::new("plan_lexicon_grid")
                                    .striped(true)
                                    .num_columns(5)
                                    .spacing([10.0, 4.0])
                                    .show(ui, |ui| {
                                        ui.strong("ID");
                                        ui.strong("词条");
                                        ui.strong("释义");
                                        ui.strong("词性");
                                        ui.strong("引入章节");
                                        ui.end_row();
                                        for w in &state.current.global_vocab {
                                            ui.monospace(&w.id);
                                            ui.strong(&w.term);
                                            ui.label(&w.translation);
                                            ui.weak(&w.pos);
                                            ui.monospace(&w.introduced_in_section);
                                            ui.end_row();
                                        }
                                    });
                            });
                    }
                }
                PlanTab::Json => {
                    let pretty = serde_json::to_string_pretty(&state.current).unwrap_or_default();
                    ScrollArea::vertical()
                        .id_salt("course_plan_json_scroll")
                        .show(ui, |ui| {
                            ui.monospace(pretty);
                        });
                }
            }
        });

    state.open = open;
    jump
}
