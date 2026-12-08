//! Whole-Course Planning modal window (`CoursePlanStore` + syllabus import + per-section generation).
//!
//! Mirrors `tool/gui/src/widgets/course_plan_window.py`.

use std::path::PathBuf;
use std::sync::{mpsc, Arc};

use egui::{Context, RichText, ScrollArea, TextEdit};
use serde_json::{json, Value};
use tokio::runtime::Runtime;
use turna_ai::{
    assign_deterministic_plan_ids, load_source_text, parse_syllabus_heuristic,
    run_generation_pipeline, validate_course_plan, AiClient, AiConfig, CoursePlan,
    CoursePlanParams, CoursePlanStore, DraftGenerationRequest, GenerationMode,
};
use turna_course_core::{apply_section_merge, parse_section_draft, CourseStore, ImportStrategy};

use crate::theme::{BRAND_TEAL, DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::views::SelectedNode;

enum PlanEvent {
    SectionDraftReady { section_id: String, draft: Value },
    Error(String),
}

pub struct CoursePlanWindowState {
    pub open: bool,
    pub store_root: PathBuf,
    pub saved_plans: Vec<CoursePlan>,
    pub current: CoursePlan,
    pub busy: bool,
    pub notice: Option<(String, bool)>,
    rx: mpsc::Receiver<PlanEvent>,
    tx: mpsc::Sender<PlanEvent>,
}

impl CoursePlanWindowState {
    pub fn new(store_root: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        let ps = CoursePlanStore::new(&store_root);
        let saved_plans = ps.list_plans();
        let current = saved_plans.first().cloned().unwrap_or_else(|| {
            parse_syllabus_heuristic("", &CoursePlanParams::default())
        });
        Self {
            open: false,
            store_root,
            saved_plans,
            current,
            busy: false,
            notice: None,
            rx,
            tx,
        }
    }

    fn poll(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            self.busy = false;
            match ev {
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
                        format!("章节 {section_id} 草稿已生成并保存至 drafts/，可点击「导入本节」"),
                        false,
                    ));
                }
                PlanEvent::Error(e) => {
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

    let mut open = state.open;
    let mut jump: Option<SelectedNode> = None;

    egui::Window::new("🗺 整门课程规划 (Course Planner)")
        .open(&mut open)
        .resizable(true)
        .default_size([780.0, 560.0])
        .show(ctx, |ui| {
            // Top bar: load syllabus / save plan
            ui.horizontal(|ui| {
                if ui.button("📄 载入教学纲领...").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("纲领文档", &["md", "txt", "docx"])
                        .pick_file()
                    {
                        match load_source_text(&path) {
                            Ok(text) => {
                                state.current =
                                    parse_syllabus_heuristic(&text, &state.current.params);
                                assign_deterministic_plan_ids(&mut state.current);
                                state.current.warnings = validate_course_plan(&state.current);
                                state.notice = Some((
                                    format!(
                                        "已解析纲领：识别 {} 个章节",
                                        state.current.sections.len()
                                    ),
                                    false,
                                ));
                            }
                            Err(e) => {
                                state.notice = Some((format!("读取纲领失败: {e}"), true));
                            }
                        }
                    }
                }
                if ui.button("💾 保存规划").clicked() {
                    assign_deterministic_plan_ids(&mut state.current);
                    state.current.warnings = validate_course_plan(&state.current);
                    let ps = CoursePlanStore::new(&state.store_root);
                    match ps.save_plan(&state.current) {
                        Ok(p) => {
                            state.saved_plans = ps.list_plans();
                            state.notice = Some((format!("已保存规划至 {}", p.display()), false));
                        }
                        Err(e) => state.notice = Some((format!("保存失败: {e}"), true)),
                    }
                }
                if state.busy {
                    ui.spinner();
                    ui.label("正在逐节生成草稿...");
                }
            });

            if let Some((msg, is_err)) = &state.notice {
                ui.colored_label(if *is_err { DANGER_RED } else { SUCCESS_GREEN }, msg);
            }
            ui.separator();

            // Parameters
            ui.horizontal_wrapped(|ui| {
                ui.label("规划名:");
                ui.add(TextEdit::singleline(&mut state.current.params.title).desired_width(180.0));
                ui.label("目标语言:");
                ui.add(
                    TextEdit::singleline(&mut state.current.params.target_lang).desired_width(50.0),
                );
                ui.label("CEFR:");
                ui.add(
                    TextEdit::singleline(&mut state.current.params.cefr_range).desired_width(70.0),
                );
                ui.label("新词预算:");
                let mut wb = state.current.params.new_word_budget as u32;
                if ui.add(egui::DragValue::new(&mut wb).range(10..=2000)).changed() {
                    state.current.params.new_word_budget = wb as usize;
                }
            });

            if !state.current.warnings.is_empty() {
                ui.add_space(4.0);
                for w in &state.current.warnings {
                    ui.colored_label(WARN_AMBER, format!("⚠ {w}"));
                }
            }
            ui.separator();

            // Section outline table
            let mut gen_sec_id: Option<String> = None;
            let mut import_sec_id: Option<String> = None;

            ScrollArea::vertical()
                .max_height(360.0)
                .id_salt("course_plan_sections_scroll")
                .show(ui, |ui| {
                    for sec in &mut state.current.sections {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.colored_label(BRAND_TEAL, RichText::new(&sec.id).strong());
                                ui.add(TextEdit::singleline(&mut sec.title).desired_width(190.0));
                                ui.add(TextEdit::singleline(&mut sec.level).desired_width(45.0));
                                let status = if sec.generated { "✓ 已生成" } else { "待生成" };
                                ui.weak(status);
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if sec.generated
                                            && ui
                                                .add_enabled(
                                                    course_store.is_loaded(),
                                                    egui::Button::new("📥 导入本节"),
                                                )
                                                .clicked()
                                        {
                                            import_sec_id = Some(sec.id.clone());
                                        }
                                        if ui
                                            .add_enabled(!state.busy, egui::Button::new("🤖 生成本节"))
                                            .clicked()
                                        {
                                            gen_sec_id = Some(sec.id.clone());
                                        }
                                    },
                                );
                            });
                            if !sec.can_do.is_empty() {
                                ui.weak(format!("Can-Do: {}", sec.can_do));
                            }
                        });
                        ui.add_space(4.0);
                    }
                });

            if let Some(sid) = gen_sec_id {
                if let Some(sec) = state.current.sections.iter().find(|s| s.id == sid).cloned() {
                    let req = DraftGenerationRequest {
                        topic: format!("{} — {}", sec.title, sec.can_do),
                        level: sec.level.clone(),
                        unit_count: 1,
                        lessons_per_unit: sec.lesson_count.max(1),
                        template: "intro".to_string(),
                        mode: GenerationMode::Fast,
                        extra_prompt: state.current.params.constraints.clone(),
                        target_lang: state.current.params.target_lang.clone(),
                        grounded_pool: json!({
                            "sectionId": sec.id,
                            "newWordIds": sec.new_word_ids,
                            "reviewWordIds": sec.review_word_ids,
                        }),
                        skip_fix: true,
                        skip_explain: true,
                    };
                    let client = Arc::clone(ai_client);
                    let cfg = ai_cfg.clone();
                    let tx = state.tx.clone();
                    let ctx_c = ctx.clone();
                    state.busy = true;
                    rt.spawn(async move {
                        match run_generation_pipeline(&client, &cfg, &req, None).await {
                            Ok(res) => {
                                let _ = tx.send(PlanEvent::SectionDraftReady {
                                    section_id: sid,
                                    draft: res.section_json,
                                });
                            }
                            Err(e) => {
                                let _ = tx.send(PlanEvent::Error(e.to_string()));
                            }
                        }
                        ctx_c.request_repaint();
                    });
                }
            }

            if let Some(sid) = import_sec_id {
                let ps = CoursePlanStore::new(&state.store_root);
                if let Some(draft) = ps.load_section_draft(&state.current.id, &sid) {
                    match parse_section_draft(&draft) {
                        Ok(sec) => {
                            let (new_sid, _) =
                                apply_section_merge(course_store, sec, ImportStrategy::AppendAsNew);
                            state.notice = Some((
                                format!("已以 APPEND_AS_NEW 导入章节 `{new_sid}`，请按 Ctrl+S 保存"),
                                false,
                            ));
                            jump = Some(SelectedNode::Section(new_sid));
                        }
                        Err(e) => {
                            state.notice = Some((format!("草稿解析失败: {e}"), true));
                        }
                    }
                }
            }
        });

    state.open = open;
    jump
}
