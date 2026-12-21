//! Whole-Course Planning modal window:
//! - Persistent store (`tool/var/course_plans/` when in repo) + switcher & delete
//! - PDF/DOCX/MD/TXT syllabus loading + heuristic parse + LLM syllabus brief extraction
//! - Full `CoursePlanParams` controls (`level_from`/`level_to`, `lessons_per_section`,
//!   `lessons_per_unit`, `new_word_budget`, `token_budget`, `can_do`, `constraints`)
//! - Existing `CourseBundle` resource injection + prior-section spiral word injection
//! - Hard `token_budget` enforcement & live progress bar
//! - Draft Viewer modal + Web Preview + resource-merging import
//!
//! Mirrors `retired-python-gui/src/widgets/course_plan_window.py`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use egui::{ComboBox, Context, ScrollArea, TextEdit};
use serde_json::{json, Value};
use tokio::runtime::Runtime;
use turna_ai::{
    ai_extract_syllabus_brief, ai_generate_course_plan_with_context, ai_refine_syllabus_params,
    assign_deterministic_plan_ids, load_source_text, parse_syllabus_heuristic,
    run_generation_pipeline, validate_course_plan, AiClient, AiConfig, CoursePlan,
    CoursePlanParams, CoursePlanStore, DraftGenerationRequest, GenerationMode, PlannedSection,
};
use turna_course_core::{
    apply_section_merge, merge_section_resources_into_bundle, parse_section_draft,
    validate_section_for_merge, CourseStore, ImportStrategy,
};

use crate::theme::{DANGER_RED, SUCCESS_GREEN, WARN_AMBER};
use crate::views::SelectedNode;

#[derive(Debug, Clone)]
pub enum CoursePlanAction {
    None,
    JumpToNode(SelectedNode),
    OpenWebPreview(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PlanTab {
    #[default]
    Outline,
    Lexicon,
    Json,
}

#[allow(clippy::large_enum_variant)]
enum PlanEvent {
    SyllabusBriefReady(String),
    SyllabusParamsRefined(CoursePlanParams),
    FullPlanReady(CoursePlan),
    SectionDraftReady {
        section_id: String,
        draft: Value,
        tokens_delta: u64,
        single_run: bool,
    },
    BatchProgress(String),
    BatchFinished {
        ok: usize,
        fail: usize,
        budget_stopped: bool,
        cancelled: bool,
        errors: Vec<String>,
    },
    Error(String),
}

struct CachedDraftView {
    section_id: String,
    parsed_section: Option<turna_course_core::Section>,
    pretty_json: String,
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
    pub mode_initialized: bool,
    pub auto_continue_next: bool,
    pending_auto_next: bool,
    pub viewing_draft: Option<(String, Value)>,
    pub busy: bool,
    pub cancel_flag: Arc<AtomicBool>,
    pub notice: Option<(String, bool)>,
    plans_loaded: bool,
    plan_rev: u64,
    cached_plan_json: Option<(u64, String)>,
    cached_draft_view: Option<CachedDraftView>,
    rx: mpsc::Receiver<PlanEvent>,
    tx: mpsc::Sender<PlanEvent>,
}

impl CoursePlanWindowState {
    pub fn new(store_root: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        // Lazy-load saved plans on first dialog open instead of reading disk at cold startup.
        let current = parse_syllabus_heuristic("", &CoursePlanParams::default());
        Self {
            open: false,
            store_root,
            saved_plans: Vec::new(),
            current,
            syllabus_hint: String::new(),
            tab: PlanTab::Outline,
            import_strategy: ImportStrategy::AppendAsNew,
            gen_mode: GenerationMode::Refine,
            mode_initialized: false,
            auto_continue_next: false,
            pending_auto_next: false,
            viewing_draft: None,
            busy: false,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            notice: None,
            plans_loaded: false,
            plan_rev: 0,
            cached_plan_json: None,
            cached_draft_view: None,
            rx,
            tx,
        }
    }

    fn mark_plan_changed(&mut self) {
        self.plan_rev = self.plan_rev.wrapping_add(1);
    }

    fn ensure_plans_loaded(&mut self) {
        if self.plans_loaded {
            return;
        }
        self.plans_loaded = true;
        let ps = CoursePlanStore::new(&self.store_root);
        self.saved_plans = ps.list_plans();
        if let Some(first) = self.saved_plans.first().cloned() {
            self.current = first;
            self.mark_plan_changed();
        }
    }

    fn set_viewing_draft(&mut self, sid: String, draft: Value) {
        let parsed_section = parse_section_draft(&draft).ok();
        let pretty_json = serde_json::to_string_pretty(&draft).unwrap_or_default();
        self.cached_draft_view = Some(CachedDraftView {
            section_id: sid.clone(),
            parsed_section,
            pretty_json,
        });
        self.viewing_draft = Some((sid, draft));
    }

    fn poll(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                PlanEvent::SyllabusBriefReady(brief) => {
                    self.busy = false;
                    self.current.syllabus_brief = brief.clone();
                    if self.current.params.can_do.trim().is_empty() {
                        self.current.params.can_do = brief;
                    }
                    self.mark_plan_changed();
                    let ps = CoursePlanStore::new(&self.store_root);
                    let _ = ps.save_plan(&self.current);
                    self.notice = Some(("✨ 已提炼教学纲领摘要".to_string(), false));
                }
                PlanEvent::SyllabusParamsRefined(refined) => {
                    self.busy = false;
                    self.current.params = refined;
                    self.mark_plan_changed();
                    let ps = CoursePlanStore::new(&self.store_root);
                    let _ = ps.save_plan(&self.current);
                    self.notice = Some((
                        "✨ AI 已根据纲领精炼规划参数（起止等级 / 章节数 / 课数 / 词预算 / Can-Do）".to_string(),
                        false,
                    ));
                }
                PlanEvent::FullPlanReady(plan) => {
                    self.busy = false;
                    let ps = CoursePlanStore::new(&self.store_root);
                    let _ = ps.save_plan(&plan);
                    self.current = plan;
                    self.mark_plan_changed();
                    self.saved_plans = ps.list_plans();
                    self.plans_loaded = true;
                    self.notice = Some((
                        format!(
                            "✨ AI 已生成整门课程大纲：{} 章，全局词表 {} 词",
                            self.current.sections.len(),
                            self.current.global_vocab.len()
                        ),
                        false,
                    ));
                }
                PlanEvent::SectionDraftReady {
                    section_id,
                    draft,
                    tokens_delta,
                    single_run,
                } => {
                    let ps = CoursePlanStore::new(&self.store_root);
                    let _ = ps.save_section_draft(&self.current.id, &section_id, &draft);
                    self.current.usage_total_tokens =
                        self.current.usage_total_tokens.saturating_add(tokens_delta);
                    if let Some(sec) = self
                        .current
                        .sections
                        .iter_mut()
                        .find(|s| s.id == section_id)
                    {
                        sec.generated = true;
                    }
                    self.mark_plan_changed();
                    if self
                        .cached_draft_view
                        .as_ref()
                        .is_some_and(|c| c.section_id == section_id)
                    {
                        self.cached_draft_view = None;
                    }
                    let _ = ps.save_plan(&self.current);
                    if single_run && self.auto_continue_next {
                        self.pending_auto_next = true;
                    }
                    self.notice = Some((
                        format!("章节 {section_id} 草稿已保存至 drafts/，可点击「查看/导入」"),
                        false,
                    ));
                }
                PlanEvent::BatchProgress(msg) => {
                    self.notice = Some((msg, false));
                }
                PlanEvent::BatchFinished {
                    ok,
                    fail,
                    budget_stopped,
                    cancelled,
                    errors,
                } => {
                    self.busy = false;
                    let mut suffix = String::new();
                    if cancelled {
                        suffix.push_str("（用户已手动取消）");
                    } else if budget_stopped {
                        suffix.push_str("（已触发 Token 预算上限，提前停止）");
                    }
                    if !errors.is_empty() {
                        suffix.push_str(&format!(" · 示例错误: {}", errors[0]));
                    }
                    self.notice = Some((
                        format!("批量生成结束：成功 {ok} 章，失败 {fail} 章{suffix}"),
                        fail > 0 || budget_stopped || cancelled,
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

fn build_section_generation_request(
    sec: &PlannedSection,
    sec_idx: usize,
    all_sections: &[PlannedSection],
    global_vocab: &[turna_ai::PlannedWord],
    target_lang: &str,
    default_lessons_per_unit: usize,
    mode: GenerationMode,
) -> DraftGenerationRequest {
    let prior_word_ids: Vec<String> = all_sections[..sec_idx]
        .iter()
        .flat_map(|s| s.new_word_ids.iter().cloned())
        .collect();
    let mut vocab_pool: Vec<Value> = Vec::new();
    // Primary grounded pool: new_word_ids + review_word_ids
    for w in global_vocab {
        if sec.new_word_ids.contains(&w.id) {
            vocab_pool.push(json!({
                "id": w.id,
                "term": w.term,
                "translation": w.translation,
                "pos": w.pos,
                "tag": "new"
            }));
        } else if sec.review_word_ids.contains(&w.id) {
            vocab_pool.push(json!({
                "id": w.id,
                "term": w.term,
                "translation": w.translation,
                "pos": w.pos,
                "tag": "review"
            }));
        }
    }
    // Prior-section words as secondary reuse context
    for w in global_vocab {
        if vocab_pool.len() >= 120 {
            break;
        }
        if !sec.new_word_ids.contains(&w.id)
            && !sec.review_word_ids.contains(&w.id)
            && prior_word_ids.contains(&w.id)
        {
            vocab_pool.push(json!({
                "id": w.id,
                "term": w.term,
                "translation": w.translation,
                "pos": w.pos,
                "tag": "prior_reuse"
            }));
        }
    }

    let lpu = if sec.lessons_per_unit > 0 {
        sec.lessons_per_unit.clamp(1, 8)
    } else {
        default_lessons_per_unit.clamp(1, 8)
    };
    let units_needed = if sec.unit_count > 0 {
        sec.unit_count.clamp(1, 6)
    } else {
        sec.lesson_count.max(1).div_ceil(lpu).clamp(1, 6)
    };
    let template = sec
        .template_mix
        .first()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("intro")
        .to_string();

    let mut prompt_parts = Vec::new();
    if !sec.can_do.trim().is_empty() {
        prompt_parts.push(format!("Can-Do: {}", sec.can_do.trim()));
    }
    if !sec.brief.trim().is_empty() {
        prompt_parts.push(format!("章节设计说明: {}", sec.brief.trim()));
    }
    if sec.template_mix.len() > 1 {
        prompt_parts.push(format!("推荐课型序列: {}", sec.template_mix.join(" → ")));
    }

    DraftGenerationRequest {
        topic: sec.title.clone(),
        level: sec.level.clone(),
        unit_count: units_needed,
        lessons_per_unit: lpu,
        template,
        mode,
        extra_prompt: prompt_parts.join("\n"),
        target_lang: target_lang.to_string(),
        grounded_pool: json!({ "vocab": vocab_pool }),
        existing_course_resources: None,
        chat_context: Vec::new(),
        skip_fix: mode == GenerationMode::Fast,
        skip_explain: true,
    }
}

pub fn show_course_plan_window(
    ctx: &Context,
    state: &mut CoursePlanWindowState,
    course_store: &mut CourseStore,
    ai_client: &Arc<AiClient>,
    ai_cfg: &AiConfig,
    rt: &Runtime,
) -> CoursePlanAction {
    if !state.open {
        return CoursePlanAction::None;
    }
    state.ensure_plans_loaded();
    if !state.mode_initialized {
        state.gen_mode = if ai_cfg.pipeline_default_mode.eq_ignore_ascii_case("fast") {
            GenerationMode::Fast
        } else {
            GenerationMode::Refine
        };
        state.mode_initialized = true;
    }
    state.poll();
    if state.busy {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    let mut open = state.open;
    let mut action = CoursePlanAction::None;
    let mut trigger_single_gen_idx: Option<usize> = None;

    // Honor "auto-continue to next section" after single-section completion
    if state.pending_auto_next && !state.busy {
        state.pending_auto_next = false;
        let budget = state.current.params.token_budget;
        if budget > 0 && state.current.usage_total_tokens >= budget {
            state.notice = Some((
                format!(
                    "已达到 Token 预算上限（{}/{}），自动停止继续生成。",
                    state.current.usage_total_tokens, budget
                ),
                true,
            ));
        } else if let Some(next_idx) = state.current.sections.iter().position(|s| !s.generated) {
            trigger_single_gen_idx = Some(next_idx);
        }
    }

    crate::ui_kit::responsive_window("整门课程规划", ctx, [900.0, 650.0])
        .open(&mut open)
        .resizable(true)
        .show(ctx, |ui| {
            // Saved plans bar
            ui.horizontal_wrapped(|ui| {
                ui.label("已保存规划:");
                let mut switch_plan: Option<CoursePlan> = None;
                let mut delete_plan_id: Option<String> = None;
                ComboBox::from_id_salt("saved_plans_combo")
                    .selected_text(format!(
                        "{} ({})",
                        state.current.params.title, state.current.id
                    ))
                    .width(240.0)
                    .show_ui(ui, |ui| {
                        for p in &state.saved_plans {
                            let sel = p.id == state.current.id;
                            if ui
                                .selectable_label(
                                    sel,
                                    format!("{} ({} 章)", p.params.title, p.sections.len()),
                                )
                                .clicked()
                            {
                                switch_plan = Some(p.clone());
                            }
                        }
                    });
                if let Some(p) = switch_plan {
                    state.current = p;
                    state.mark_plan_changed();
                }
                if ui.small_button("➕ 新建规划").clicked() {
                    state.current = parse_syllabus_heuristic("", &CoursePlanParams::default());
                    state.syllabus_hint.clear();
                    state.mark_plan_changed();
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
                            .unwrap_or_else(|| {
                                parse_syllabus_heuristic("", &CoursePlanParams::default())
                            });
                        state.mark_plan_changed();
                        state.notice = Some((format!("已删除规划 {pid}"), false));
                    }
                }
                ui.separator();
                let gen_done = state
                    .current
                    .sections
                    .iter()
                    .filter(|s| s.generated)
                    .count();
                let gen_total = state.current.sections.len();
                let budget_lbl = if state.current.params.token_budget > 0 {
                    format!(
                        " · Tokens {}/{}",
                        state.current.usage_total_tokens, state.current.params.token_budget
                    )
                } else {
                    format!(" · Tokens {}", state.current.usage_total_tokens)
                };
                ui.weak(format!("进度 {gen_done}/{gen_total}{budget_lbl}"));
            });

            ui.separator();

            // Action bar
            ui.horizontal_wrapped(|ui| {
                if ui.button("📄 载入教学纲领 (.md/.txt/.docx/.pdf)...").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("纲领文档", &["md", "txt", "docx", "pdf"])
                        .pick_file()
                    {
                        match load_source_text(&path) {
                            Ok(text) => {
                                state.syllabus_hint = text.clone();
                                state.current =
                                    parse_syllabus_heuristic(&text, &state.current.params);
                                assign_deterministic_plan_ids(&mut state.current);
                                state.current.warnings = validate_course_plan(&state.current);
                                state.mark_plan_changed();
                                state.notice = Some((
                                    format!(
                                        "已启发式解析纲领：共 {} 章（可点「AI 提炼摘要」或「AI 生成整门大纲」）",
                                        state.current.sections.len()
                                    ),
                                    false,
                                ));
                            }
                            Err(e) => state.notice = Some((format!("读取失败: {e}"), true)),
                        }
                    }
                }
                if !state.syllabus_hint.trim().is_empty()
                    && ui
                        .add_enabled(!state.busy, egui::Button::new("🧭 AI 精炼纲领参数"))
                        .clicked()
                {
                    state.busy = true;
                    state.cancel_flag = Arc::new(AtomicBool::new(false));
                    let cancel = state.cancel_flag.clone();
                    let client = ai_client.clone();
                    let cfg = ai_cfg.clone();
                    let raw = state.syllabus_hint.clone();
                    let base = state.current.params.clone();
                    let tx = state.tx.clone();
                    rt.spawn(async move {
                        match ai_refine_syllabus_params(&client, &cfg, &raw, &base, Some(&cancel))
                            .await
                        {
                            Ok(refined) => {
                                let _ = tx.send(PlanEvent::SyllabusParamsRefined(refined));
                            }
                            Err(e) => {
                                let _ = tx.send(PlanEvent::Error(e.to_string()));
                            }
                        }
                    });
                }
                if !state.syllabus_hint.trim().is_empty()
                    && ui
                        .add_enabled(!state.busy, egui::Button::new("📝 AI 提炼纲领摘要"))
                        .clicked()
                {
                    state.busy = true;
                    state.cancel_flag = Arc::new(AtomicBool::new(false));
                    let cancel = state.cancel_flag.clone();
                    let client = ai_client.clone();
                    let cfg = ai_cfg.clone();
                    let raw = state.syllabus_hint.clone();
                    let tx = state.tx.clone();
                    rt.spawn(async move {
                        match ai_extract_syllabus_brief(&client, &cfg, &raw, Some(&cancel)).await {
                            Ok(brief) => {
                                let _ = tx.send(PlanEvent::SyllabusBriefReady(brief));
                            }
                            Err(e) => {
                                let _ = tx.send(PlanEvent::Error(e.to_string()));
                            }
                        }
                    });
                }
                if ui
                    .add_enabled(
                        !state.busy,
                        egui::Button::new("✨ AI 生成整门课程大纲与全局词表"),
                    )
                    .clicked()
                {
                    state.busy = true;
                    state.cancel_flag = Arc::new(AtomicBool::new(false));
                    let cancel = state.cancel_flag.clone();
                    let client = ai_client.clone();
                    let cfg = ai_cfg.clone();
                    let params = state.current.params.clone();
                    let hint = state.syllabus_hint.clone();
                    let existing_bundle = course_store.is_loaded().then(|| course_store.bundle.clone());
                    let tx = state.tx.clone();
                    state.notice = Some((
                        "正在调用 AI 生成整门课程大纲与螺旋词汇表（已注入当前课程已有词库）...".to_string(),
                        false,
                    ));
                    rt.spawn(async move {
                        match ai_generate_course_plan_with_context(
                            &client,
                            &cfg,
                            params,
                            &hint,
                            existing_bundle.as_ref(),
                            Some(&cancel),
                        )
                        .await
                        {
                            Ok(plan) => {
                                let _ = tx.send(PlanEvent::FullPlanReady(plan));
                            }
                            Err(e) => {
                                let _ = tx.send(PlanEvent::Error(e.to_string()));
                            }
                        }
                    });
                }

                let pending_count = state
                    .current
                    .sections
                    .iter()
                    .filter(|s| !s.generated)
                    .count();
                if ui
                    .add_enabled(
                        !state.busy && pending_count > 0,
                        egui::Button::new(format!(
                            "🚀 顺序批量生成全部待生成章节 ({pending_count})"
                        )),
                    )
                    .clicked()
                {
                    let pending_secs: Vec<_> = state
                        .current
                        .sections
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| !s.generated)
                        .map(|(i, s)| (i, s.clone()))
                        .collect();
                    state.busy = true;
                    state.cancel_flag = Arc::new(AtomicBool::new(false));
                    let cancel = state.cancel_flag.clone();
                    let client = ai_client.clone();
                    let cfg = ai_cfg.clone();
                    let tx = state.tx.clone();
                    let target_lang = state.current.params.target_lang.clone();
                    let all_sections = state.current.sections.clone();
                    let global_vocab = state.current.global_vocab.clone();
                    let lessons_per_unit = state.current.params.lessons_per_unit.clamp(1, 8);
                    let token_budget = state.current.params.token_budget;
                    let mut used_tokens = state.current.usage_total_tokens;
                    let mode = state.gen_mode;
                    rt.spawn(async move {
                        let total = pending_secs.len();
                        let mut ok = 0usize;
                        let mut fail = 0usize;
                        let mut budget_stopped = false;
                        let mut cancelled = false;
                        let mut errors = Vec::new();
                        for (pos, (sec_idx, sec)) in pending_secs.into_iter().enumerate() {
                            if cancel.load(Ordering::Relaxed) {
                                cancelled = true;
                                break;
                            }
                            if token_budget > 0 && used_tokens >= token_budget {
                                budget_stopped = true;
                                break;
                            }
                            let _ = tx.send(PlanEvent::BatchProgress(format!(
                                "正在批量生成 [{}/{}] {}...",
                                pos + 1,
                                total,
                                sec.title
                            )));
                            let req = build_section_generation_request(
                                &sec,
                                sec_idx,
                                &all_sections,
                                &global_vocab,
                                &target_lang,
                                lessons_per_unit,
                                mode,
                            );
                            let t0 = client.usage.snapshot().total_tokens;
                            match run_generation_pipeline(&client, &cfg, &req, Some(&cancel)).await {
                                Ok(res) => {
                                    let delta =
                                        client.usage.snapshot().total_tokens.saturating_sub(t0);
                                    used_tokens = used_tokens.saturating_add(delta);
                                    ok += 1;
                                    let _ = tx.send(PlanEvent::SectionDraftReady {
                                        section_id: sec.id,
                                        draft: res.section_json,
                                        tokens_delta: delta,
                                        single_run: false,
                                    });
                                }
                                Err(turna_ai::AiError::Cancelled) => {
                                    cancelled = true;
                                    break;
                                }
                                Err(e) => {
                                    fail += 1;
                                    let msg = format!("{}: {e}", sec.title);
                                    let _ = tx.send(PlanEvent::BatchProgress(format!(
                                        "生成失败：{msg}"
                                    )));
                                    errors.push(msg);
                                }
                            }
                        }
                        let _ = tx.send(PlanEvent::BatchFinished {
                            ok,
                            fail,
                            budget_stopped,
                            cancelled,
                            errors,
                        });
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

            // Full CoursePlanParams controls
            let mut params_changed = false;
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("标题:");
                    params_changed |= ui
                        .add(
                            TextEdit::singleline(&mut state.current.params.title)
                                .desired_width(150.0),
                        )
                        .changed();
                    ui.label("语言:");
                    params_changed |= ui
                        .add(
                            TextEdit::singleline(&mut state.current.params.target_lang)
                                .desired_width(42.0),
                        )
                        .changed();
                    ui.label("起止 CEFR:");
                    params_changed |= ui
                        .add(
                            TextEdit::singleline(&mut state.current.params.level_from)
                                .desired_width(36.0),
                        )
                        .changed();
                    ui.label("→");
                    params_changed |= ui
                        .add(
                            TextEdit::singleline(&mut state.current.params.level_to)
                                .desired_width(36.0),
                        )
                        .changed();
                    ui.label("章数:");
                    params_changed |= ui
                        .add(
                            egui::DragValue::new(&mut state.current.params.section_count)
                                .range(1..=24),
                        )
                        .changed();
                    ui.label("课/章:");
                    params_changed |= ui
                        .add(
                            egui::DragValue::new(&mut state.current.params.lessons_per_section)
                                .range(1..=60),
                        )
                        .changed();
                    ui.label("课/单元:");
                    params_changed |= ui
                        .add(
                            egui::DragValue::new(&mut state.current.params.lessons_per_unit)
                                .range(1..=8),
                        )
                        .changed();
                    ui.label("词预算:");
                    params_changed |= ui
                        .add(
                            egui::DragValue::new(&mut state.current.params.new_word_budget)
                                .range(20..=2000),
                        )
                        .changed();
                    ui.label("Token 预算(0不限):");
                    params_changed |= ui
                        .add(
                            egui::DragValue::new(&mut state.current.params.token_budget)
                                .speed(1000.0)
                                .range(0..=5_000_000),
                        )
                        .changed();
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label("总体 Can-Do:");
                    params_changed |= ui
                        .add(
                            TextEdit::singleline(&mut state.current.params.can_do)
                                .hint_text("课程总体交际能力目标...")
                                .desired_width(240.0),
                        )
                        .changed();
                    ui.label("约束:");
                    params_changed |= ui
                        .add(
                            TextEdit::singleline(&mut state.current.params.constraints)
                                .hint_text("风格、语法顺序或题材约束...")
                                .desired_width(200.0),
                        )
                        .changed();
                    ui.selectable_value(&mut state.gen_mode, GenerationMode::Fast, "快速");
                    ui.selectable_value(&mut state.gen_mode, GenerationMode::Refine, "精修");
                    ui.checkbox(&mut state.auto_continue_next, "完成后自动继续下一节");
                    ComboBox::from_id_salt("plan_import_strategy")
                        .selected_text(match state.import_strategy {
                            ImportStrategy::AppendAsNew => "追加为新章节",
                            ImportStrategy::SkipExisting => "跳过已有章节",
                            ImportStrategy::MergeSkipExisting => "合并（跳过已有）",
                            ImportStrategy::MergeOverwriteExisting => "合并（覆盖已有）",
                            ImportStrategy::ForceReplace => "整节替换",
                        })
                        .width(120.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut state.import_strategy,
                                ImportStrategy::AppendAsNew,
                                "追加为新章节",
                            );
                            ui.selectable_value(
                                &mut state.import_strategy,
                                ImportStrategy::SkipExisting,
                                "跳过已有章节",
                            );
                            ui.selectable_value(
                                &mut state.import_strategy,
                                ImportStrategy::MergeSkipExisting,
                                "合并（跳过已有）",
                            );
                            ui.selectable_value(
                                &mut state.import_strategy,
                                ImportStrategy::MergeOverwriteExisting,
                                "合并（覆盖已有）",
                            );
                            ui.selectable_value(
                                &mut state.import_strategy,
                                ImportStrategy::ForceReplace,
                                "整节替换",
                            );
                        });
                });
            });
            if params_changed {
                state.mark_plan_changed();
            }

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
                    let mut view_sec_id: Option<String> = None;
                    let mut sec_edited = false;
                    ScrollArea::vertical()
                        .id_salt("course_plan_sections_scroll")
                        .show(ui, |ui| {
                            let p_cp = crate::theme::palette(ui.ctx());
                            for (idx, sec) in state.current.sections.iter_mut().enumerate() {
                                crate::ui_kit::inset_panel(ui, |ui| {
                                    crate::ui_kit::responsive_action_row(
                                        ui,
                                        620.0,
                                        |ui| {
                                            crate::ui_kit::soft_badge(
                                                ui,
                                                &format!("#{}", idx + 1),
                                                p_cp.accent_text,
                                            );
                                            ui.monospace(&sec.id);
                                            let tw = crate::ui_kit::clamped_width(ui, 200.0, 110.0);
                                            if ui
                                                .add(
                                                    TextEdit::singleline(&mut sec.title)
                                                        .desired_width(tw),
                                                )
                                                .changed()
                                            {
                                                sec_edited = true;
                                            }
                                            if ui
                                                .add(
                                                    TextEdit::singleline(&mut sec.level)
                                                        .desired_width(44.0),
                                                )
                                                .changed()
                                            {
                                                sec_edited = true;
                                            }
                                            ui.weak(format!(
                                                "新词 {} · 复习 {}",
                                                sec.new_word_ids.len(),
                                                sec.review_word_ids.len()
                                            ));
                                        },
                                        |ui| {
                                            if sec.generated {
                                                if ui.small_button("导入本节").clicked() {
                                                    import_sec_id = Some(sec.id.clone());
                                                }
                                                if ui.small_button("查看草稿").clicked() {
                                                    view_sec_id = Some(sec.id.clone());
                                                }
                                            }
                                            if ui
                                                .add_enabled(
                                                    !state.busy,
                                                    egui::Button::new(if sec.generated {
                                                        "重新生成"
                                                    } else {
                                                        "生成本节"
                                                    }),
                                                )
                                                .clicked()
                                            {
                                                gen_idx = Some(idx);
                                            }
                                        },
                                    );
                                    ui.add_space(4.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.weak("Can-Do:");
                                        let cw = crate::ui_kit::clamped_field_width(ui, 540.0, 24.0);
                                        if ui
                                            .add(
                                                TextEdit::singleline(&mut sec.can_do)
                                                    .desired_width(cw),
                                            )
                                            .changed()
                                        {
                                            sec_edited = true;
                                        }
                                    });
                                });
                                ui.add_space(5.0);
                            }
                        });
                    if sec_edited {
                        state.mark_plan_changed();
                    }

                    if let Some(sid) = view_sec_id {
                        let ps = CoursePlanStore::new(&state.store_root);
                        if let Some(draft) = ps.load_section_draft(&state.current.id, &sid) {
                            state.set_viewing_draft(sid, draft);
                        }
                    }

                    if let Some(idx) = gen_idx.or(trigger_single_gen_idx) {
                        let budget = state.current.params.token_budget;
                        if budget > 0 && state.current.usage_total_tokens >= budget {
                            state.notice = Some((
                                format!(
                                    "已达 Token 预算上限（{}/{}），请先提高预算后再生成。",
                                    state.current.usage_total_tokens, budget
                                ),
                                true,
                            ));
                        } else if let Some(sec) = state.current.sections.get(idx).cloned() {
                            state.busy = true;
                            state.cancel_flag = Arc::new(AtomicBool::new(false));
                            let cancel = state.cancel_flag.clone();
                            let client = ai_client.clone();
                            let cfg = ai_cfg.clone();
                            let tx = state.tx.clone();
                            let req = build_section_generation_request(
                                &sec,
                                idx,
                                &state.current.sections,
                                &state.current.global_vocab,
                                &state.current.params.target_lang,
                                state.current.params.lessons_per_unit,
                                state.gen_mode,
                            );
                            rt.spawn(async move {
                                let t0 = client.usage.snapshot().total_tokens;
                                match run_generation_pipeline(&client, &cfg, &req, Some(&cancel))
                                    .await
                                {
                                    Ok(res) => {
                                        let delta = client
                                            .usage
                                            .snapshot()
                                            .total_tokens
                                            .saturating_sub(t0);
                                        let _ = tx.send(PlanEvent::SectionDraftReady {
                                            section_id: sec.id,
                                            draft: res.section_json,
                                            tokens_delta: delta,
                                            single_run: true,
                                        });
                                        let _ = tx.send(PlanEvent::BatchFinished {
                                            ok: 1,
                                            fail: 0,
                                            budget_stopped: false,
                                            cancelled: false,
                                            errors: Vec::new(),
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(PlanEvent::Error(e.to_string()));
                                    }
                                }
                            });
                        }
                    }

                    if let Some(sid) = import_sec_id {
                        let ps = CoursePlanStore::new(&state.store_root);
                        if let Some(draft) = ps.load_section_draft(&state.current.id, &sid) {
                            match parse_section_draft(&draft) {
                                Ok(mut section) => {
                                    let errs = validate_section_for_merge(
                                        &course_store.bundle,
                                        &section,
                                        false,
                                    );
                                    if !errs.is_empty() {
                                        state.notice = Some((
                                            format!(
                                                "合并校验拦截（{} 项）：{}",
                                                errs.len(),
                                                errs.into_iter().take(3).collect::<Vec<_>>().join("；")
                                            ),
                                            true,
                                        ));
                                    } else {
                                        let (v_add, e_add, g_add) =
                                            merge_section_resources_into_bundle(
                                                &mut course_store.bundle,
                                                &mut section,
                                            );
                                        let (imported_id, _summary) = apply_section_merge(
                                            course_store,
                                            section,
                                            state.import_strategy,
                                        );
                                        state.notice = Some((
                                            format!(
                                                "已导入章节 {imported_id} 并合并资源（词+{v_add} 表达+{e_add} 语法+{g_add}，支持 Ctrl+Z 撤销）"
                                            ),
                                            false,
                                        ));
                                        action = CoursePlanAction::JumpToNode(
                                            SelectedNode::Section(imported_id),
                                        );
                                    }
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
                        let p_lex = crate::theme::palette(ui.ctx());
                        let avail_w = (ui.available_width() - 16.0).max(400.0);
                        let col_id = (avail_w * 0.14).clamp(72.0, 120.0);
                        let col_term = (avail_w * 0.22).clamp(100.0, 190.0);
                        let col_pos = (avail_w * 0.11).clamp(56.0, 96.0);
                        let col_sec = (avail_w * 0.16).clamp(80.0, 140.0);
                        let col_trans =
                            (avail_w - col_id - col_term - col_pos - col_sec - 32.0).max(110.0);

                        // Sticky header outside ScrollArea
                        egui::Frame::new()
                            .fill(p_lex.bg_elevated)
                            .inner_margin(egui::Margin::symmetric(6, 4))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    ui.add_sized([col_id, 18.0], egui::Label::new(egui::RichText::new("ID").strong()).truncate());
                                    ui.add_sized([col_term, 18.0], egui::Label::new(egui::RichText::new("词条").strong()).truncate());
                                    ui.add_sized([col_trans, 18.0], egui::Label::new(egui::RichText::new("释义").strong()).truncate());
                                    ui.add_sized([col_pos, 18.0], egui::Label::new(egui::RichText::new("词性").strong()).truncate());
                                    ui.add_sized([col_sec, 18.0], egui::Label::new(egui::RichText::new("引入章节").strong()).truncate());
                                });
                            });
                        ui.separator();

                        let total_vocab = state.current.global_vocab.len();
                        let row_h = 24.0;
                        ScrollArea::vertical()
                            .id_salt("course_plan_lexicon_scroll")
                            .show_rows(ui, row_h, total_vocab, |ui, row_range| {
                                let start = row_range.start.min(total_vocab);
                                let end = row_range.end.min(total_vocab);
                                for idx in start..end {
                                    let w = &state.current.global_vocab[idx];
                                    ui.push_id(idx, |ui| {
                                        let row_fill = if idx % 2 == 1 {
                                            p_lex.bg_surface
                                        } else {
                                            egui::Color32::TRANSPARENT
                                        };
                                        egui::Frame::new()
                                            .fill(row_fill)
                                            .inner_margin(egui::Margin::symmetric(6, 2))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 8.0;
                                                    ui.add_sized(
                                                        [col_id, 18.0],
                                                        egui::Label::new(
                                                            egui::RichText::new(&w.id).monospace(),
                                                        )
                                                        .truncate(),
                                                    );
                                                    ui.add_sized(
                                                        [col_term, 18.0],
                                                        egui::Label::new(
                                                            egui::RichText::new(&w.term).strong(),
                                                        )
                                                        .truncate(),
                                                    );
                                                    ui.add_sized(
                                                        [col_trans, 18.0],
                                                        egui::Label::new(&w.translation).truncate(),
                                                    )
                                                    .on_hover_text(&w.translation);
                                                    ui.add_sized(
                                                        [col_pos, 18.0],
                                                        egui::Label::new(
                                                            egui::RichText::new(&w.pos).weak(),
                                                        )
                                                        .truncate(),
                                                    );
                                                    ui.add_sized(
                                                        [col_sec, 18.0],
                                                        egui::Label::new(
                                                            egui::RichText::new(
                                                                &w.introduced_in_section,
                                                            )
                                                            .monospace(),
                                                        )
                                                        .truncate(),
                                                    );
                                                });
                                            });
                                    });
                                }
                            });
                    }
                }
                PlanTab::Json => {
                    let cache_valid = state
                        .cached_plan_json
                        .as_ref()
                        .is_some_and(|(r, _)| *r == state.plan_rev);
                    if !cache_valid {
                        let pretty = serde_json::to_string_pretty(&state.current).unwrap_or_default();
                        state.cached_plan_json = Some((state.plan_rev, pretty));
                    }
                    let pretty = state
                        .cached_plan_json
                        .as_ref()
                        .map(|(_, s)| s.as_str())
                        .unwrap_or_default();
                    ScrollArea::vertical()
                        .id_salt("course_plan_json_scroll")
                        .show(ui, |ui| {
                            ui.monospace(pretty);
                        });
                }
            }
        });

    // Draft Viewer & Web Preview modal (uses cached parsed Section & pre-formatted JSON)
    if state.viewing_draft.is_some() {
        let needs_rebuild = match (state.viewing_draft.as_ref(), state.cached_draft_view.as_ref()) {
            (Some((sid, _)), Some(c)) => c.section_id != *sid,
            (Some(_), None) => true,
            _ => false,
        };
        if needs_rebuild {
            if let Some((sid, draft_val)) = state.viewing_draft.as_ref() {
                let parsed_section = parse_section_draft(draft_val).ok();
                let pretty_json = serde_json::to_string_pretty(draft_val).unwrap_or_default();
                state.cached_draft_view = Some(CachedDraftView {
                    section_id: sid.clone(),
                    parsed_section,
                    pretty_json,
                });
            }
        }
        let mut d_open = true;
        if let Some(cached) = state.cached_draft_view.as_ref() {
            let sid_str = cached.section_id.as_str();
            let target_lang = state.current.params.target_lang.as_str();
            crate::ui_kit::responsive_window(
                format!("规划章节草稿预览 ({sid_str})"),
                ctx,
                [660.0, 480.0],
            )
            .open(&mut d_open)
            .resizable(true)
            .show(ctx, |ui| {
                if let Some(ref sec) = cached.parsed_section {
                    ui.horizontal(|ui| {
                        if ui.button("🌐 在浏览器打开本地 HTML 预览").clicked() {
                            let html = turna_media::render_section_preview_html_with_vocab(
                                sec,
                                target_lang,
                                &course_store.bundle.vocab,
                                false,
                            );
                            let out_path = std::env::temp_dir()
                                .join(format!("turna_plan_draft_{sid_str}.html"));
                            if std::fs::write(&out_path, html).is_ok() {
                                let uri = format!(
                                    "file:///{}",
                                    out_path.to_string_lossy().replace('\\', "/")
                                );
                                ctx.open_url(egui::OpenUrl::new_tab(uri));
                            }
                        }
                        let imported_in_course = course_store
                            .bundle
                            .sections
                            .iter()
                            .any(|s| s.id == sec.id);
                        if imported_in_course
                            && ui.button("💬 打开审校预览与反馈对话框").clicked()
                        {
                            action = CoursePlanAction::OpenWebPreview(sec.id.clone());
                        }
                    });
                }
                ui.separator();
                ScrollArea::vertical().show(ui, |ui| {
                    ui.monospace(&cached.pretty_json);
                });
            });
        }
        if !d_open {
            state.viewing_draft = None;
            state.cached_draft_view = None;
        }
    } else if state.cached_draft_view.is_some() {
        state.cached_draft_view = None;
    }

    state.open = open;
    action
}
